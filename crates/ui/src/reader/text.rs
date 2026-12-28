//! Text over the pages: recognised words that can be selected, looked up and corrected,
//! and their translation lettered where they were.
use super::{Reader, act, stage::Stage};
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use rune::{Family, Image, SurfaceFit, TextEdit};
use std::collections::HashMap;
use sumiya_core::{AiSettings, CancellationToken, Ctl, NoticeLevel, PageId, Priority};
use sumiya_i18n::t;
use sumiya_services::{
    reading::{Area, Lettered, PageWords, TextRegion},
    text::Match,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Off,
    /// The words of the page can be selected.
    Words,
    /// They are replaced by their translation.
    Translation,
}
struct Shown {
    words: PageWords,
    /// The patches of the sheet, ready to be drawn.
    images: Vec<(Area, Image)>,
}
#[derive(Default)]
pub struct Layer {
    mode: Mode,
    pages: HashMap<PageId, Shown>,
    /// Being read right now.
    busy: HashMap<PageId, CancellationToken>,
    interrupted: std::collections::HashSet<PageId>,
    recipe: Option<(AiSettings, String, bool, bool)>,
}
impl Layer {
    pub fn mode(&self) -> Mode {
        self.mode
    }
    /// What was read for one way of showing it does not serve another.
    pub fn set(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            self.forget(|_| false);
        }
    }
    /// A cropped page has different coordinates. A change of language or font also
    /// invalidates both the overlays and requests that have not come back yet.
    pub fn follow(&mut self, ai: &AiSettings, language: &str, crop: bool, rtl: bool) {
        if self
            .recipe
            .as_ref()
            .is_none_or(|(a, l, c, r)| a != ai || l != language || *c != crop || *r != rtl)
        {
            self.forget(|_| false);
            self.recipe = Some((ai.clone(), language.to_owned(), crop, rtl));
        }
    }
    pub fn begin(&mut self, page: PageId, scope: &CancellationToken) -> Option<CancellationToken> {
        if self.pages.contains_key(&page)
            || self.busy.contains_key(&page)
            || self.interrupted.contains(&page)
        {
            return None;
        }
        let cancel = scope.child_token();
        self.busy.insert(page, cancel.clone());
        Some(cancel)
    }
    pub fn is_busy(&self) -> bool {
        self.mode != Mode::Off && !self.busy.is_empty()
    }
    pub fn put(&mut self, ui: &Ui, page: PageId, words: PageWords) {
        self.busy.remove(&page);
        let images = words
            .sheet
            .iter()
            .flat_map(|s| &s.patches)
            .map(|(area, picture)| (*area, ui.covers.image(picture.clone())))
            .collect();
        self.pages.insert(page, Shown { words, images });
    }
    pub fn forget(&mut self, keep: impl Fn(PageId) -> bool) {
        self.pages.retain(|p, _| keep(*p));
        self.interrupted.retain(|p| keep(*p));
        self.busy.retain(|p, token| {
            let wanted = keep(*p);
            if !wanted {
                token.cancel();
            }
            wanted
        });
    }
    pub fn interrupted(&mut self, page: PageId) {
        self.busy.remove(&page);
        self.interrupted.insert(page);
    }
    pub fn retry_interrupted(&mut self) -> bool {
        let any = !self.interrupted.is_empty();
        self.interrupted.clear();
        any
    }

    /// Read a page again, because its text was corrected.
    fn drop_page(&mut self, page: PageId) {
        self.pages.remove(&page);
    }
}

/// The size at which a text fills its balloon, in points: the room a text needs grows
/// with the square of its size.
fn fitting(text: &str, w: f32, h: f32) -> f32 {
    let letters = text.chars().count().max(1) as f32;
    let longest = text
        .split_whitespace()
        .map(|w| w.chars().count())
        .max()
        .unwrap_or(1) as f32;
    // A letter is about half as wide as the type is large, a line a quarter more than it.
    let by_area = (w * h / (letters * 0.55 * 1.25)).sqrt();
    let by_word = w / (longest * 0.58);
    (by_area.min(by_word) * 0.92).clamp(8., 40.)
}

/// The regions of the pages on the sheet, placed in the coordinates of the sheet.
pub fn overlay(r: &Reader, stage: &Stage) -> Vec<El> {
    let c = p();
    let mut out = Vec::new();
    if r.text.mode == Mode::Off {
        return out;
    }
    let point = |px: f64| stage.room.points(px);
    for placed in &stage.sheet.pages {
        let Some(shown) = r.text.pages.get(&placed.page) else {
            continue;
        };
        let from = placed.columns.map_or(0., |c| c.0);
        let top = placed.y - stage.origin();
        // Clip the lettering as well as the replacement patches and hit targets.
        // Parts outside a split or a crop must never appear in the margin.
        let clip = placed.columns.is_some() || r.prefs.style.crop;
        let start = out.len();
        let left = if clip { -from } else { placed.x };
        let y = if clip { 0. } else { top };
        let name = |what: &str, i: usize| {
            format!("{what}-{}-{}-{i}", placed.page.chapter, placed.page.index)
        };
        // Half of a page cut in two shows only its own half.
        let visible = |a: &Area| {
            let x = f64::from(a.x) * placed.w - from;
            x + f64::from(a.w) * placed.w > 0. && x < placed.shown()
        };
        let place = |a: &Area| {
            el().absolute(
                point(left + f64::from(a.x) * placed.w),
                point(y + f64::from(a.y) * placed.h),
            )
            .size(
                point(f64::from(a.w) * placed.w),
                point(f64::from(a.h) * placed.h),
            )
        };
        if let Some(sheet) = &shown.words.sheet {
            for (i, (area, image)) in shown
                .images
                .iter()
                .enumerate()
                .filter(|(_, x)| visible(&x.0))
            {
                out.push(
                    place(area)
                        .key(name("patch", i))
                        .inert()
                        .pixels_fit(image.pixels(), SurfaceFit::Fill),
                );
            }
            out.extend(lettering(
                sheet,
                placed.w,
                |x, dy| (point(left + x), point(y + dy)),
                stage,
                &name,
            ));
        }
        for (i, region) in shown
            .words
            .regions
            .iter()
            .enumerate()
            .filter(|(_, x)| visible(&x.area))
        {
            let (page, japanese, one) = (placed.page, shown.words.japanese, region.clone());
            let a = region.area;
            let (w, h) = (
                point(f64::from(a.w) * placed.w),
                point(f64::from(a.h) * placed.h),
            );
            let words = region.translation.as_ref().unwrap_or(&region.text).clone();
            out.push(
                place(&a)
                    .key(name("text", i))
                    .role("button")
                    .label(words.clone())
                    .focusable(true)
                    .radius(3.)
                    .border(
                        1.,
                        if region.translation.is_some() {
                            Color::TRANSPARENT
                        } else {
                            c.accent.alpha(0.35)
                        },
                    )
                    .hover_border(c.accent)
                    .cursor(Cursor::Pointer)
                    .child(
                        // Selectable, but invisible: the page already shows it.
                        text(words.clone())
                            .font(TextStyle::new(fitting(&words, w, h), 500.))
                            .color(Color::TRANSPARENT)
                            .selectable(true)
                            .wrap(),
                    )
                    .on_press(move |ui: &mut Ui, _: &mut Tx| open(ui, page, &one, japanese)),
            );
        }
        if clip && out.len() > start {
            let visible = el()
                .absolute(point(placed.x), point(top))
                .size(point(placed.shown()), point(placed.h))
                .clip_rounded(0.)
                .children(out.drain(start..));
            out.push(visible);
        }
    }
    out
}
/// The translated words, line by line, where the page had its own.
fn lettering(
    sheet: &Lettered,
    width: f64,
    at: impl Fn(f64, f64) -> (f32, f32),
    stage: &Stage,
    name: &dyn Fn(&str, usize) -> String,
) -> Vec<El> {
    let scale = width / f64::from(sheet.size.0.max(1));
    let points = |px: f32| stage.room.points(f64::from(px) * scale);
    let rgb =
        |[r, g, b]: [u8; 3]| Color::srgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b));
    let mut out = Vec::new();
    for (i, x) in sheet.letterings.iter().enumerate() {
        let family = Family::intern(&x.font);
        let style = TextStyle::new(points(x.size), 600.)
            .family(family)
            .lh(points(x.line_height));
        for (n, l) in x.lines.iter().enumerate() {
            let (left, top) = at(f64::from(l.x) * scale, f64::from(l.y) * scale);
            let mut words = label(l.text.clone(), style, rgb(x.colour))
                .key(name("line", i * 100 + n))
                .absolute(left, top)
                .inert()
                .a11y_hidden()
                .nowrap();
            if let Some(ground) = x.outline {
                words = words.text_stroke(points(x.size * 0.14), rgb(ground));
            }
            out.push(words);
        }
    }
    out
}

// ── One balloon ──────────────────────────────────────────────────────────────────────
/// The words of one balloon: to copy, to look up, to put right.
struct Balloon {
    page: PageId,
    region: TextRegion,
    text: TextEdit,
    translation: Option<TextEdit>,
    japanese: bool,
    /// Nothing until the dictionary has answered.
    words: Option<Vec<Match>>,
}
fn open(ui: &mut Ui, page: PageId, region: &TextRegion, japanese: bool) {
    ui.overlays().show(Balloon {
        page,
        text: TextEdit::new(&region.text),
        translation: region.translation.as_deref().map(TextEdit::new),
        region: region.clone(),
        japanese,
        words: None,
    });
    if japanese {
        look_up(ui, page, region.id, region.text.clone());
    }
}
fn look_up(ui: &mut Ui, page: PageId, region: i64, sentence: String) {
    let app = ui.app.clone();
    ui.act(
        async move { app.text().words(sentence).await },
        move |ui, words, _| {
            if let Some(d) = ui.overlays().dialog_mut::<Balloon>()
                && d.page == page
                && d.region.id == region
            {
                d.words = Some(words);
            }
        },
    );
}
fn keep(ui: &mut Ui) {
    let Some((page, region, text, translation)) = ui.overlays().dialog::<Balloon>().map(|d| {
        (
            d.page,
            d.region.clone(),
            d.text.text.trim().to_owned(),
            d.translation.as_ref().map(|x| x.text.trim().to_owned()),
        )
    }) else {
        return;
    };
    ui.overlays().close_dialog();
    let app = ui.app.clone();
    let new_text = (text != region.text).then_some(text);
    let new_translation = translation.filter(|x| Some(x) != region.translation.as_ref());
    if new_text.is_none() && new_translation.is_none() {
        return;
    }
    let work = async move {
        let ctl = Ctl::new(Priority::Visible);
        let service = app.text();
        if let Some(text) = new_text {
            service.ai().correct_text(region.id, text, &ctl).await?;
        }
        if let Some(text) = new_translation {
            service
                .ai()
                .correct_translation(region.id, text, service.target(), &ctl)
                .await?;
        }
        Ok(())
    };
    ui.act(work, move |ui, (), _| again(ui, page));
}
fn revert(ui: &mut Ui) {
    let Some((page, id)) = ui
        .overlays()
        .dialog::<Balloon>()
        .map(|d| (d.page, d.region.id))
    else {
        return;
    };
    ui.overlays().close_dialog();
    let app = ui.app.clone();
    ui.act(
        async move {
            app.text()
                .ai()
                .revert(id, &Ctl::new(Priority::Visible))
                .await
        },
        move |ui, (), _| again(ui, page),
    );
}
fn again(ui: &mut Ui, page: PageId) {
    act(ui, |r, ui| {
        r.text.drop_page(page);
        r.read_text(ui);
    });
}
fn word(m: &Match) -> El {
    let c = p();
    let w = &m.word;
    let reading = w
        .readings
        .first()
        .map(|r| r.text.clone())
        .unwrap_or_default();
    let spelling = w
        .spellings
        .first()
        .map_or_else(|| reading.clone(), |s| s.text.clone());
    let mut head = row().w_full().gap(10.).center_y().child(
        label(spelling.clone(), body(17., 600.), c.ink)
            .selectable(true)
            .nowrap(),
    );
    if reading != spelling {
        head = head.child(
            label(reading, body(13., 480.), c.ink2)
                .selectable(true)
                .nowrap(),
        );
    }
    head = head.children(m.changes.iter().map(|x| tag(t(x.key()))));
    let mut block = col()
        .w_full()
        .py(9.)
        .gap(3.)
        .border_sides([0., 0., 1., 0.], c.line)
        .child(head);
    for (n, sense) in w.senses.iter().take(4).enumerate() {
        block = block.child(
            label(
                format!("{}. {}", n + 1, sense.meanings.join("; ")),
                body(12.5, 450.).lh(18.),
                c.ink2,
            )
            .selectable(true)
            .w_full()
            .wrap(),
        );
    }
    block
}
impl Dialog for Balloon {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let name = |key: &str| label(t(key), body(12.5, 540.), c.ink2);
        let mut content = col()
            .w_full()
            .gap(6.)
            .child(name("text-original"))
            .child(area(
                Field {
                    key: "balloon-text",
                    glyph: None,
                    hint: "".into(),
                    edit: &self.text,
                },
                64.,
                |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.text),
                |_, _| {},
            ));
        if let Some(edit) = &self.translation {
            content = content
                .child(el().h(4.))
                .child(name("text-translation"))
                .child(area(
                    Field {
                        key: "balloon-translation",
                        glyph: None,
                        hint: "".into(),
                        edit,
                    },
                    64.,
                    |ui: &mut Ui| {
                        ui.overlays()
                            .dialog_mut::<Self>()
                            .and_then(|d| d.translation.as_mut())
                    },
                    |_, _| {},
                ));
        }
        if self.japanese {
            content = content.child(el().h(6.)).child(name("dictionary-title"));
            content = match &self.words {
                None => content.child(spinner(18., c.accent_ink)),
                Some(words) if words.is_empty() => {
                    content.child(label(t("dictionary-none"), body(13., 450.), c.ink3))
                }
                Some(words) => content.children(words.iter().map(word)),
            };
        }
        let copied = self.translation.as_ref().unwrap_or(&self.text).text.clone();
        dialog(
            "balloon",
            t("text-balloon"),
            520.,
            dialog_scroll("balloon-scroll", content),
            vec![
                button("balloon-revert", t("text-revert"))
                    .quiet()
                    .on(|ui, _| revert(ui)),
                button("balloon-copy", t("text-copy"))
                    .quiet()
                    .glyph(&icons::COPY)
                    .on(move |ui, tx| {
                        tx.copy(copied.clone());
                        ui.overlays().toast(NoticeLevel::Success, t("text-copied"));
                    }),
                button("balloon-save", t("save"))
                    .primary()
                    .on(|ui, _| keep(ui)),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::ChapterId;

    #[test]
    fn a_page_is_read_once_for_each_way_of_showing_it() {
        let page = |i| PageId::new(ChapterId(1), i);
        let mut layer = Layer::default();
        layer.set(Mode::Words);
        let scope = CancellationToken::new();
        let first = layer.begin(page(1), &scope).unwrap();
        assert!(layer.begin(page(1), &scope).is_none() && layer.is_busy());
        layer.forget(|p| p.index != 1);
        assert!(first.is_cancelled());
        let next = layer.begin(page(1), &scope).unwrap();
        layer.set(Mode::Translation);
        assert!(next.is_cancelled());
        let ai = AiSettings::default();
        layer.follow(&ai, "en", false, false);
        let work = layer.begin(page(1), &scope).unwrap();
        layer.follow(&ai, "en", false, false);
        assert!(!work.is_cancelled());
        layer.follow(&ai, "it", false, false);
        assert!(work.is_cancelled());
        let other = layer.begin(page(1), &scope).unwrap();
        layer.follow(&ai, "it", true, false);
        assert!(other.is_cancelled());
        let left_to_right = layer.begin(page(1), &scope).unwrap();
        layer.follow(&ai, "it", true, true);
        assert!(left_to_right.is_cancelled());
        let last = layer.begin(page(1), &scope).unwrap();
        layer.set(Mode::Off);
        assert!(last.is_cancelled() && !scope.is_cancelled() && !layer.is_busy());
    }
    #[test]
    fn an_interrupted_neighbour_does_not_remove_the_current_translation() {
        let first = PageId::new(ChapterId(4), 1);
        let next = PageId::new(ChapterId(4), 2);
        let scope = CancellationToken::new();
        let mut layer = Layer::default();
        layer.set(Mode::Translation);
        let current = layer.begin(first, &scope).unwrap();
        layer.begin(next, &scope).unwrap();
        layer.interrupted(next);
        assert_eq!(layer.mode(), Mode::Translation);
        assert!(!current.is_cancelled());
        assert!(layer.begin(first, &scope).is_none());
        assert!(layer.begin(next, &scope).is_none());
        assert!(layer.retry_interrupted());
        assert!(layer.begin(next, &scope).is_some());
        assert!(!current.is_cancelled());
    }

    #[test]
    fn words_fit_their_balloon() {
        let short = fitting("No!", 80., 60.);
        let long = fitting(
            "I have been looking for you everywhere since this morning",
            80.,
            60.,
        );
        assert!(short > long && long >= 8. && short <= 40.);
        // The longest word sets a limit too.
        assert!(fitting("incomprehensibilities", 60., 400.) < 9.);
    }
}
