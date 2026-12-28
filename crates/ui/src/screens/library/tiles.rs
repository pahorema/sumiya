//! The faces a title has on shelves, wherever a shelf is.
use crate::{Route, Ui, kit::*};
use sumiya_core::{Appearance, LibraryView, MangaId, MangaSummary, Publication, ReadingState};
use sumiya_i18n::{Named, number, percent, relative, t, t_args};

/// Which titles are being dragged.
pub struct Titles(pub Vec<MangaId>);

/// Open the page of a title. Its cover travels there from the tile it was pressed on.
pub fn open(ui: &mut Ui, m: &MangaSummary) {
    ui.opening = Some(m.clone());
    ui.go(Route::Manga(m.id));
}
/// Get the cover of a tile ready to fly while it is being pressed: a flight starts from
/// something that was already on screen under that name.
pub fn ready(tile: El, m: &MangaSummary) -> El {
    let m = m.clone();
    tile.on_pressing_change(move |ui: &mut Ui, on, _| {
        if on {
            ui.opening = Some(m.clone());
        }
    })
}
/// Press on a title outside the library: Ctrl opens it in a tab of its own.
pub fn press(ui: &mut Ui, tx: &Tx, m: &MangaSummary) {
    if tx.mods().cmd {
        ui.open_tab(Route::Manga(m.id), false);
    } else {
        open(ui, m);
    }
}

/// How tall the words under a cover are.
pub fn caption_height(view: LibraryView) -> f32 {
    // Gaps are fixed; only the individual line heights scale and round.
    let title = (17. * frame().text).round();
    match view {
        LibraryView::Compact => 7. + title,
        _ => 8. + 2. * title + 2. + (16. * frame().text).round(),
    }
}
pub fn cover_height(width: f32) -> f32 {
    (width * 1.5).round()
}

/// How much of a title is left, in words.
pub fn left(m: &MangaSummary) -> String {
    if m.counts.total == 0 {
        t("title-no-chapters").into_owned()
    } else if m.counts.unread == 0 {
        t("chapter-read").into_owned()
    } else {
        t_args("title-left", &[("count", &m.counts.unread.to_string())])
    }
}
/// Whoever made it, or at least where it comes from.
pub fn credit(m: &MangaSummary) -> String {
    match &m.author {
        Some(author) => author.clone(),
        None if m.source.is_local() => t("sources-local").into_owned(),
        None => m.source_name.clone(),
    }
}

/// The cover alone, as large as asked.
pub fn art(ui: &Ui, m: &MangaSummary, w: f32, h: f32) -> El {
    let face = cover(ui.covers.get(m.id, m.cover_revision, w), &m.title, w, h);
    if ui.opening.as_ref().is_some_and(|o| o.id == m.id) {
        face.matched(format!("cover-{}", m.id))
    } else {
        face
    }
}

/// The cover with what the reader wants to see on it.
pub fn face(ui: &Ui, m: &MangaSummary, w: f32, chosen: Option<bool>) -> El {
    let c = p();
    let look = &ui.settings().appearance;
    let h = cover_height(w);
    let mut face = el()
        .size(w, h)
        .child(art(ui, m, w, h))
        .child(marks(m, look, w));
    if look.show_progress && m.counts.unread > 0 && m.counts.read() > 0 {
        face = face.child(
            el().absolute(0., h - 4.)
                .size(w, 4.)
                .fill(c.bg.alpha(0.72))
                .a11y_hidden()
                .child(el().h(4.).w_frac(m.counts.fraction()).fill(c.accent)),
        );
    }
    if chosen == Some(true) {
        face = face.child(
            el().absolute(0., 0.)
                .size(w, h)
                .radius(3.)
                .fill(c.accent.alpha(0.18))
                .border(3., c.accent)
                .inert()
                .a11y_hidden(),
        );
    }
    face
}
/// Page markers on the fore-edge, and small labels at the foot.
fn marks(m: &MangaSummary, look: &Appearance, w: f32) -> El {
    let c = p();
    let flag = |fill: Color, ink: Color, glyph: Option<&'static Icon>, value: String| {
        row()
            .h((21. * frame().text).round())
            .min_w(24.)
            .px(6.)
            .gap(3.)
            .center()
            .corners([0., 2., 2., 0.])
            .fill(fill)
            .children(glyph.map(|g| icon(g, 11.).color(ink)))
            .child(label(value, figures(13., 700.), ink).nowrap())
    };
    let mut side = col().absolute(0., 10.).gap(3.).items_start().a11y_hidden();
    if look.show_unread && m.counts.unread > 0 {
        side = side.child(flag(
            c.accent,
            c.on_accent,
            None,
            number(f64::from(m.counts.unread)),
        ));
    }
    if look.show_saved && m.counts.saved > 0 && !m.source.is_local() {
        side = side.child(flag(
            c.surface,
            c.ink,
            Some(&icons::DOWNLOAD),
            number(f64::from(m.counts.saved)),
        ));
    }
    let slip = |words: String| {
        row()
            .h((18. * frame().text).round())
            .max_w(w - 12.)
            .px(5.)
            .center()
            .radius(2.)
            .fill(c.surface)
            .child(label(words, body(10.5, 640.), c.ink).truncate())
    };
    let mut foot = row()
        .pin(Some(6.), None, Some(6.), Some(9.))
        .gap(3.)
        .justify_end()
        .flex_wrap()
        .a11y_hidden();
    if look.show_source {
        let name = if m.source.is_local() {
            t("sources-local-short").into_owned()
        } else {
            m.source_name.clone()
        };
        foot = foot.child(slip(name));
    }
    if look.show_language
        && let Some(language) = &m.language
    {
        foot = foot.child(slip(language.to_uppercase()));
    }
    el().absolute(0., 0.)
        .size(w, cover_height(w))
        .inert()
        .child(side)
        .child(foot)
}

/// Words under a cover.
pub fn caption(m: &MangaSummary, view: LibraryView) -> El {
    let c = p();
    let pin = m
        .pinned
        .then(|| icon(&icons::PIN, 12.).color(c.accent_ink).mt(3.));
    if view == LibraryView::Compact {
        return row().w_full().gap(4.).items_start().children(pin).child(
            label(
                m.title.clone(),
                body(12., 580.).lh((17. * frame().text).round()),
                c.ink,
            )
            .grow(1.)
            .shrink()
            .truncate()
            .group_color(c.accent_ink),
        );
    }
    col()
        .w_full()
        .gap(2.)
        .child(
            row().w_full().gap(5.).items_start().children(pin).child(
                label(
                    m.title.clone(),
                    body(13., 600.).lh((17. * frame().text).round()),
                    c.ink,
                )
                .grow(1.)
                .shrink()
                .wrap()
                .max_lines(2)
                .group_color(c.accent_ink),
            ),
        )
        .child(
            label(
                credit(m),
                body(11.5, 450.).lh((16. * frame().text).round()),
                c.ink3,
            )
            .w_full()
            .truncate(),
        )
}

/// A cover with its caption. Whoever uses it says what a press does.
pub fn tile(
    ui: &Ui,
    key: String,
    m: &MangaSummary,
    w: f32,
    view: LibraryView,
    chosen: Option<bool>,
) -> El {
    col()
        .key(key)
        .role("button")
        .label(spoken(m))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(w)
        .gap(if view == LibraryView::Compact { 7. } else { 8. })
        .hover_group()
        .press_scale(0.985)
        .child(face(ui, m, w, chosen))
        .child(caption(m, view))
}
/// What a screen reader says for a title.
pub fn spoken(m: &MangaSummary) -> String {
    format!("{}, {}, {}", m.title, credit(m), left(m))
}

/// A row of a home page, drawn from titles: covers with a line of news under each.
pub fn story(ui: &Ui, key: String, m: &MangaSummary, w: f32, line: String) -> El {
    let c = p();
    let cover = ui.strip_cover(key.as_str(), |visible| {
        if visible {
            face(ui, m, w, None)
        } else {
            el().size(w, cover_height(w))
        }
    });
    col()
        .key(key)
        .role("button")
        .label(format!("{}, {line}", m.title))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(w)
        .gap(8.)
        .hover_group()
        .press_scale(0.985)
        .child(cover)
        .child(
            col()
                .w_full()
                .gap(2.)
                .child(
                    label(
                        m.title.clone(),
                        body(13., 600.).lh((17. * frame().text).round()),
                        c.ink,
                    )
                    .w_full()
                    .truncate()
                    .group_color(c.accent_ink),
                )
                .child(
                    label(
                        line,
                        body(11.5, 450.).lh((16. * frame().text).round()),
                        c.ink3,
                    )
                    .w_full()
                    .wrap()
                    .max_lines(2),
                ),
        )
}

/// Columns of the list that fit in a width, from the most to the least useful.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    Progress,
    State,
    Read,
    Rating,
    Source,
    Latest,
}
impl Column {
    const fn width(self) -> f32 {
        match self {
            Self::Progress => 150.,
            Self::State => 110.,
            Self::Read | Self::Latest => 120.,
            Self::Rating => 104.,
            Self::Source => 150.,
        }
    }
}
pub fn columns_for(width: f32) -> Vec<Column> {
    use Column::*;
    let mut room = width - 340.;
    let mut fit = Vec::new();
    for column in [Progress, State, Read, Rating, Source, Latest] {
        room -= column.width() * frame().text.max(1.) + 14.;
        if room < 0. {
            break;
        }
        fit.push(column);
    }
    // They are read in this order, whatever their importance.
    fit.sort_by_key(|c| match c {
        Source => 0,
        State => 1,
        Rating => 2,
        Read => 3,
        Latest => 4,
        Progress => 5,
    });
    fit
}
pub fn column_width(column: Column) -> f32 {
    column.width() * frame().text.max(1.)
}

pub fn row_height() -> f32 {
    (dense(84., 70., 52.) * frame().text).round()
}
pub fn list_row(ui: &Ui, key: String, m: &MangaSummary, columns: &[Column]) -> El {
    let c = p();
    let h = row_height();
    let art_h = h - dense(18., 14., 10.);
    let art_w = (art_h / 1.5).round();
    let quiet = |s: String| label(s, body(12.5, 460.), c.ink2).w_full().truncate();
    let mut line = row()
        .key(key)
        .role("button")
        .label(spoken(m))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(h)
        .pl(8.)
        .pr(6.)
        .gap(14.)
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .hover(c.hover)
        .hover_group()
        .child(art(ui, m, art_w, art_h));
    let mut name = row().w_full().gap(6.).center_y();
    if m.pinned {
        name = name.child(icon(&icons::PIN, 13.).color(c.accent_ink));
    }
    let words = col()
        .grow(1.)
        .shrink()
        .min_w(0.)
        .gap(3.)
        .child(
            name.child(
                label(m.title.clone(), body(14., 600.), c.ink)
                    .shrink()
                    .truncate()
                    .help_when_truncated(m.title.clone()),
            ),
        )
        .child(label(credit(m), body(12., 450.), c.ink3).truncate());
    line = line.child(words);
    for column in columns {
        let cell = el().w(column_width(*column));
        line = line.child(match column {
            Column::Source => cell.child(quiet(source(m))),
            Column::State => cell.child(if m.state == ReadingState::Unset {
                el()
            } else {
                quiet(m.state.name().into_owned())
            }),
            Column::Rating => cell.child(rating(m.rating)),
            Column::Read => cell.child(m.counts.visited.map_or_else(el, |at| quiet(relative(at)))),
            Column::Latest => cell.child(m.counts.latest.map_or_else(el, |at| quiet(relative(at)))),
            Column::Progress => cell.child(progress(m)),
        });
    }
    if !columns.contains(&Column::Progress) {
        line = line.child(
            label(
                left(m),
                figures(14., 600.),
                if m.counts.unread > 0 {
                    c.accent_ink
                } else {
                    c.ink3
                },
            )
            .nowrap(),
        );
    }
    line
}
pub fn source(m: &MangaSummary) -> String {
    if m.source.is_local() {
        t("sources-local").into_owned()
    } else {
        m.source_name.clone()
    }
}
/// Stars that are only looked at.
pub fn rating(value: Option<u8>) -> El {
    let c = p();
    let Some(value) = value else { return el() };
    row()
        .gap(5.)
        .center_y()
        .child(icon(&icons::STAR_ON, 13.).color(c.accent_ink))
        .child(label(
            // To the half star, as they are given.
            number((f64::from(value) / 10.).round() / 2.),
            figures(13.5, 600.),
            c.ink2,
        ))
}
pub fn progress(m: &MangaSummary) -> El {
    let c = p();
    let counts = &m.counts;
    if counts.total == 0 {
        return el();
    }
    col()
        .w_full()
        .gap(6.)
        .child(
            row()
                .w_full()
                .justify_between()
                .child(label(
                    t_args(
                        "of-total",
                        &[
                            ("done", &number(f64::from(counts.read()))),
                            ("total", &number(f64::from(counts.total))),
                        ],
                    ),
                    figures(13., 560.),
                    c.ink2,
                ))
                .child(label(
                    percent(counts.fraction()),
                    figures(13., 500.),
                    c.ink3,
                )),
        )
        .child(meter_with(
            counts.fraction(),
            3.,
            if counts.unread == 0 { c.ink3 } else { c.accent },
        ))
}

pub fn detail_height() -> f32 {
    let art = dense(174., 162., 144.);
    (art + dense(28., 24., 16.)).max(150. * frame().text)
}
/// The title with everything a decision needs, for few large tiles.
pub fn detailed(ui: &Ui, key: String, m: &MangaSummary, w: f32, synopsis: Option<&str>) -> El {
    let c = p();
    let h = detail_height();
    let art_h = h - dense(28., 24., 16.);
    let art_w = (art_h / 1.5).round();
    let mut facts: Vec<String> = Vec::new();
    if m.state != ReadingState::Unset {
        facts.push(m.state.name().into_owned());
    }
    if m.publication != Publication::Unknown {
        facts.push(m.publication.name().into_owned());
    }
    facts.extend(m.year.map(|y| y.to_string()));
    facts.push(source(m));
    let mut name = row().w_full().gap(6.).center_y();
    if m.pinned {
        name = name.child(icon(&icons::PIN, 13.).color(c.accent_ink));
    }
    name = name.child(
        label(m.title.clone(), display(18., 620.), c.ink)
            .grow(1.)
            .shrink()
            .truncate()
            .group_color(c.accent_ink)
            .help_when_truncated(m.title.clone()),
    );
    name = name.child(rating(m.rating));
    let words = col()
        .grow(1.)
        .shrink()
        .min_w(0.)
        .h(art_h)
        .gap(4.)
        .child(name)
        .child(
            label(credit(m), body(12.5, 500.), c.ink2)
                .w_full()
                .truncate(),
        )
        .child(
            label(facts.join("  ·  "), body(12., 450.), c.ink3)
                .w_full()
                .truncate(),
        )
        .child(
            el().w_full()
                .grow(1.)
                .shrink()
                .min_h(0.)
                .pt(4.)
                .clip_rounded(0.)
                .child(
                    label(
                        synopsis.unwrap_or_default().to_owned(),
                        body(12.5, 440.).lh((18. * frame().text).round()),
                        c.ink2,
                    )
                    .w_full()
                    .wrap()
                    .max_lines(if frame().text > 1.2 { 2 } else { 3 }),
                ),
        )
        .child(progress(m));
    row()
        .key(key)
        .role("button")
        .label(spoken(m))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(w)
        .h(h)
        .gap(16.)
        .items_start()
        .hover_group()
        .child(art(ui, m, art_w, art_h))
        .child(words)
}
