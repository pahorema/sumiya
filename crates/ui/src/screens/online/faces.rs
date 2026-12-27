//! How titles found online look: on a wall, in a row that slides, in the public catalogue.
use super::{super::library::tiles, art::Art};
use crate::{Ui, kit::*, state::Screen};
use std::collections::HashMap;
use sumiya_core::MangaSummary;
use sumiya_i18n::t;
use sumiya_metadata::Brief;

/// How wide a cover is on these pages.
pub fn wanted_width(ui: &Ui, width: f32) -> f32 {
    f32::from(ui.settings().appearance.cover_width).min((width - 16.) / 2.)
}
/// Marks the line of a list whose details are open: a quiet ground and one stroke.
pub fn opened(line: El, open: bool) -> El {
    if !open {
        return line;
    }
    let c = p();
    line.fill(c.surface).child(
        el().pin(Some(0.), Some(0.), None, Some(0.))
            .w(3.)
            .fill(c.accent)
            .inert()
            .a11y_hidden(),
    )
}
/// Room for a title of two lines and one line of news.
pub fn caption_height() -> f32 {
    ((8. + 2. * 17. + 2. + 16.) * frame().text).ceil()
}
/// Says that a title is already in the library, on its cover.
pub fn kept_mark(w: f32) -> El {
    let c = p();
    row()
        .pin(Some(0.), None, None, Some(9.))
        .max_w(w)
        .h((22. * frame().text).round())
        .pl(6.)
        .pr(8.)
        .gap(5.)
        .center_y()
        .corners([0., 2., 2., 0.])
        .fill(c.accent)
        .child(icon(&icons::CHECK, 12.).color(c.on_accent))
        .child(label(t("library-in"), body(11., 640.), c.on_accent).truncate())
        .a11y_hidden()
}
fn words(title: String, line: Cow<'static, str>) -> El {
    let c = p();
    col()
        .w_full()
        .gap(2.)
        .child(
            label(
                title,
                body(13., 600.).lh((17. * frame().text).round()),
                c.ink,
            )
            .w_full()
            .wrap()
            .max_lines(2)
            .group_color(c.accent_ink),
        )
        .child(
            label(
                line,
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
    line: impl Into<Cow<'static, str>>,
    kept: bool,
    chosen: Option<bool>,
) -> El {
    let c = p();
    let line = line.into();
    let h = tiles::cover_height(w);
    let mut face = el().size(w, h).child(tiles::art(ui, m, w, h));
    if kept {
        face = face.child(kept_mark(w));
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
    let mut spoken = vec![m.title.clone()];
    spoken.extend((!line.is_empty()).then(|| line.to_string()));
    spoken.extend(kept.then(|| t("library-in").into_owned()));
    let mut tile = frame_of(key, w, spoken.join(", "));
    if let Some(on) = chosen {
        tile = tile.a11y_selected(on);
    }
    tile.child(face).child(words(m.title.clone(), line))
}
/// The same for an entry of the public catalogue.
pub fn entry_tile(
    art: &Art,
    key: String,
    b: &Brief,
    w: f32,
    line: impl Into<Cow<'static, str>>,
    kept: bool,
) -> El {
    let line = line.into();
    let title = b.titles.best().to_owned();
    let h = tiles::cover_height(w);
    let mut face = el().size(w, h).child(cover(
        b.cover.as_deref().and_then(|url| art.get(url, h)),
        &title,
        w,
        h,
    ));
    if kept {
        face = face.child(kept_mark(w));
    }
    frame_of(key, w, format!("{title}, {line}"))
        .child(face)
        .child(words(title, line))
}
fn frame_of(key: String, w: f32, spoken: String) -> El {
    col()
        .key(key)
        .role("button")
        .label(spoken)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(w)
        .gap(8.)
        .hover_group()
        .press_scale(0.985)
}

/// How far a row is, and how much of it can be seen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Slide {
    at: f32,
    max: f32,
    view: f32,
}
impl Slide {
    fn ends(self) -> (bool, bool) {
        (self.at > 1., self.at < self.max - 1.)
    }
}
#[derive(Default)]
pub struct Slides(HashMap<String, Slide>);
/// A screen with rows that slide sideways.
pub trait HasSlides: Screen {
    fn slides(&mut self) -> &mut Slides;
}
/// A row of tiles under a heading: Shift and the wheel, dragging, the arrows beside the
/// heading and the arrow keys move it.
pub fn strip<S: HasSlides>(
    slides: &Slides,
    key: String,
    title: impl Into<Cow<'static, str>>,
    note: Option<El>,
    tail: Vec<El>,
    tiles: Vec<El>,
    g: f32,
) -> El {
    let slide = slides.0.get(&key).copied().unwrap_or_default();
    let arrow = |name: &'static str, glyph: &'static Icon, tip: &'static str, by: f32, on: bool| {
        let key = key.clone();
        tool(format!("{key}-{name}"), glyph, t(tip), move |ui, tx| {
            let Some(s) = ui
                .with::<S, _>(|s, _| s.slides().0.get(&key).copied())
                .flatten()
            else {
                return;
            };
            tx.scroll_to(
                key.clone(),
                (s.at + by * s.view * 0.85).clamp(0., s.max),
                0.,
            );
        })
        .disabled(!on)
        .opacity(if on { 1. } else { 0.3 })
    };
    let mut end = row().gap(2.).center_y().children(tail);
    if !frame().mobile && slide.max > 1. {
        let (back, on) = slide.ends();
        end = end
            .child(arrow("back", &icons::PREV, "previous", -1., back))
            .child(arrow("on", &icons::NEXT, "next", 1., on));
    }
    let own = key.clone();
    col()
        .key(format!("section-{key}"))
        .w_full()
        .gap(10.)
        .child(
            col()
                .w_full()
                .px(g)
                .gap(4.)
                .child(section(title, Some(end)))
                .children(note),
        )
        .child(
            row()
                .key(key)
                .w_full()
                .scroll_x()
                .scroll_mouse_drag(true)
                .scroll_margin(g)
                .on_scroll_offset_state(move |ui: &mut Ui, at, tx| {
                    if frame().mobile {
                        tx.live_only();
                        return;
                    }
                    let now = Slide {
                        at: at.offset[0],
                        max: at.max[0],
                        view: at.viewport[0],
                    };
                    let changed = ui.with::<S, _>(|s, _| {
                        let before = s.slides().0.insert(own.clone(), now).unwrap_or_default();
                        before.ends() != now.ends() || (before.max > 1.) != (now.max > 1.)
                    });
                    // Only the arrows depend on it, and only at the ends.
                    if changed != Some(true) {
                        tx.live_only();
                    }
                })
                .child(
                    row()
                        .px(g)
                        .pb(4.)
                        .pt(2.)
                        .gap(dense(22., 18., 14.))
                        .items_start()
                        .focus_group()
                        .children(tiles),
                ),
        )
}
/// Blank covers in place of a row that is on its way.
pub fn ghost_strip(
    key: String,
    title: impl Into<Cow<'static, str>>,
    note: Option<El>,
    w: f32,
    width: f32,
    g: f32,
) -> El {
    let c = p();
    let gap = dense(22., 18., 14.);
    let count = (width / (w + gap)).ceil().clamp(2., 16.) as usize;
    col()
        .key(format!("section-{key}"))
        .w_full()
        .gap(10.)
        .child(
            col()
                .w_full()
                .px(g)
                .gap(4.)
                .child(section(title, Some(spinner(15., c.ink3))))
                .children(note),
        )
        .child(
            row()
                .w_full()
                .pl(g)
                .pb(4.)
                .pt(2.)
                .gap(gap)
                .clip_rounded(0.)
                .a11y_hidden()
                .children((0..count).map(|_| ghost(w))),
        )
}
pub fn ghost(w: f32) -> El {
    let c = p();
    col()
        .w(w)
        .min_w(w)
        .gap(8.)
        .child(
            el().size(w, tiles::cover_height(w))
                .radius(3.)
                .fill(c.surface),
        )
        .child(
            col()
                .h(caption_height() - 8.)
                .gap(7.)
                .child(el().h(10.).w(w * 0.8).radius(2.).fill(c.surface))
                .child(el().h(8.).w(w * 0.45).radius(2.).fill(c.surface)),
        )
}
