//! The chapter at a glance: all its pages as small copies, and the list of the other
//! chapters.
use super::{
    Aim, Panel, Reader, act, bars::small, dock, options::side_panel, showing, thumbs::TALL, top,
};
use crate::{Ui, kit::*};
use sumiya_core::{Chapter, ChapterId, MarkKind, PageId};
use sumiya_i18n::{number, t, t_args};

/// How wide a page of the overview wants to be, and how much of its height is shown.
const CELL: f32 = 148.;
const SHAPE: f32 = 1.46;
const CAPTION: f32 = 26.;

impl Reader {
    /// All the pages, over the whole stage.
    pub(super) fn overview(&self) -> El {
        let c = p();
        let f = frame();
        let Some(book) = self.book() else { return el() };
        let pages = book.pages();
        let gap = 14.;
        let edge = if f.w < 900. { 16. } else { 32. };
        let width = (f.w - 2. * edge).min(1680.);
        let (cols, cell) = columns(width, CELL * f.text.min(1.2), gap);
        let height = (cell * SHAPE).min(TALL).round();
        let chosen = self.picked.len();
        let mut head = row()
            .key("overview-head")
            .w_full()
            .h(56.)
            .px(((f.w - width) / 2.).floor())
            .gap(10.)
            .center_y()
            .child(label(t("reader-thumbnails"), display(23., 620.), c.ink).role("heading"))
            .child(label(number(f64::from(pages)), figures(16., 500.), c.ink3).mt(5.))
            .child(el().grow(1.));
        if chosen > 0 {
            head = head.child(label(
                t_args("selected-count", &[("count", &chosen.to_string())]),
                body(13., 520.),
                c.ink2,
            ));
        }
        if chosen > 1 {
            head = head.child(
                button("compare-picked", t("upscaling-compare"))
                    .primary()
                    .glyph(&icons::SPLIT)
                    .on(|ui, _| {
                        act(ui, |r, _| {
                            let mut pages: Vec<PageId> = r
                                .picked
                                .iter()
                                .map(|i| PageId::new(r.chapter, *i))
                                .collect();
                            pages.sort_unstable();
                            r.picked.clear();
                            r.compare_pages(pages);
                        });
                    }),
            );
        }
        head = head.child(tool(
            "overview-close",
            &icons::CLOSE,
            t("close"),
            |ui, tx| {
                act(ui, |r, ui| r.set_panel(ui, tx, None));
            },
        ));
        let rtl = self.prefs.rtl;
        let grid = wall(
            pages as usize,
            (cols, cell),
            height + CAPTION,
            gap,
            (self.chapter, pages, rtl),
            move |ui, i, width| page_cell(ui, i as u32, width, height),
            |_, _| false,
        );
        col()
            .key("overview")
            .role("dialog")
            .label(t("reader-thumbnails"))
            .absolute(0., top())
            .size(f.w, f.h - top() - dock())
            .fill(c.bg)
            .transition(transition(false))
            .child(head)
            .child(rule())
            .child(scroller(
                "overview-scroll",
                col()
                    .w_full()
                    .px(((f.w - width) / 2.).floor())
                    .pt(16.)
                    .pb(8.)
                    .child(grid),
            ))
    }
    /// Where the overview has to be scrolled for the present page to be in the middle.
    pub(super) fn overview_place(&self) -> f32 {
        let f = frame();
        let gap = 14.;
        let width = (f.w - 2. * if f.w < 900. { 16. } else { 32. }).min(1680.);
        let (cols, cell) = columns(width, CELL * f.text.min(1.2), gap);
        let line = (cell * SHAPE).min(TALL).round() + CAPTION + gap;
        let at = self.reading_pages().map_or(0, |p| p.0) as usize / cols;
        (at as f32 * line - (f.h - top() - dock() - 56. - line) / 2.).max(0.)
    }
    pub(super) fn list_place(&self) -> f32 {
        let at = self
            .list
            .iter()
            .flatten()
            .position(|ch| ch.id == self.chapter)
            .unwrap_or(0);
        let height = (52. * frame().text).round();
        (at as f32 * height - (frame().h - top() - dock() - 72. - height) / 2.).max(0.)
    }

    /// The other chapters of the title.
    pub(super) fn chapters_panel(&self) -> El {
        let c = p();
        let width = if frame().mobile {
            super::options::panel_width()
        } else {
            400f32.min(frame().w - 20.)
        };
        let mut panel = side_panel("chapters", t("reader-chapters"), false, width);
        let count = self.list.as_ref().map_or(0, Vec::len);
        panel = panel.child(
            row()
                .w_full()
                .h(52.)
                .pl(18.)
                .pr(10.)
                .gap(9.)
                .center_y()
                .child(label(t("reader-chapters"), display(20., 620.), c.ink).role("heading"))
                .child(label(number(count as f64), figures(15., 500.), c.ink3).mt(4.))
                .child(el().grow(1.))
                .child(tool(
                    "chapters-close",
                    &icons::CLOSE,
                    t("close"),
                    |ui, tx| act(ui, |r, ui| r.set_panel(ui, tx, None)),
                )),
        );
        if self.list.is_none() {
            return panel
                .child(rule())
                .child(col().w_full().px(18.).pt(8.).child(skeleton()));
        }
        let height = (52. * frame().text).round();
        let content = rows(
            count,
            height,
            (count, self.chapter),
            |ui, i| chapter_at(ui, i).map_or_else(String::new, |ch| format!("chapter-{}", ch.id)),
            move |ui, i| chapter_at(ui, i).map_or_else(el, |ch| chapter_row(ui, ch, height)),
        );
        panel.child(rule()).child(scroller(
            "chapters-scroll",
            col().w_full().px(8.).py(6.).child(content),
        ))
    }
}

fn chapter_at(ui: &Ui, i: usize) -> Option<&Chapter> {
    showing(ui)?.list.as_ref()?.get(i)
}
fn chapter_row(ui: &Ui, chapter: &Chapter, height: f32) -> El {
    let c = p();
    let Some(r) = showing(ui) else { return el() };
    let id: ChapterId = chapter.id;
    let current = id == r.chapter;
    let mut detail = Vec::new();
    if let Some(group) = chapter.scanlator.as_ref().filter(|s| !s.is_empty()) {
        detail.push(group.clone());
    }
    if let (Some(pages), false, true) = (chapter.pages, chapter.finished, chapter.progress > 0) {
        detail.push(t_args(
            "reader-page",
            &[
                ("page", &chapter.progress.to_string()),
                ("pages", &pages.to_string()),
            ],
        ));
    }
    let ink = if current {
        c.accent_ink
    } else if chapter.finished {
        c.ink3
    } else {
        c.ink
    };
    let mut words = col().grow(1.).shrink().min_w(0.).gap(2.).child(
        label(
            chapter.title.clone(),
            body(13.5, if current { 640. } else { 540. }),
            ink,
        )
        .truncate()
        .help_when_truncated(chapter.title.clone()),
    );
    if !detail.is_empty() {
        words = words.child(label(detail.join(" · "), body(11.5, 450.), c.ink3).truncate());
    }
    let mut line = row()
        .key("face")
        .role("button")
        .label(chapter.title.clone())
        .a11y_selected(current)
        .focusable(true)
        .w_full()
        .h(height)
        .px(10.)
        .gap(9.)
        .center_y()
        .radius(4.)
        .fill(if current {
            c.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .hover(c.hover)
        .press(c.press)
        .cursor(Cursor::Pointer)
        .child(words);
    if chapter.bookmark {
        line = line.child(icon(&icons::BOOKMARK_ON, 13.).color(c.accent_ink));
    }
    let local = r.book().is_some_and(|b| b.open.manga.source.is_local());
    if chapter.offline && !local {
        line = line.child(
            icon(&icons::DOWNLOAD, 14.)
                .color(c.ink3)
                .help(t("reader-saved")),
        );
    }
    if chapter.finished {
        line = line.child(
            icon(&icons::CHECK, 14.)
                .color(c.ink3)
                .help(t("reader-read")),
        );
    }
    line.on_press(move |ui: &mut Ui, tx: &mut Tx| {
        act(ui, |r, ui| {
            r.set_panel(ui, tx, None);
            if id != r.chapter {
                r.jump(ui, tx, id, Aim::Resume);
            }
        });
    })
}

/// One page of the overview. Pressing goes there; Ctrl or the tick chooses it to compare.
fn page_cell(ui: &Ui, page: u32, width: f32, height: f32) -> El {
    let c = p();
    let Some((r, book)) = showing(ui).and_then(|r| Some((r, r.book()?))) else {
        return el();
    };
    let id = PageId::new(r.chapter, page);
    let here = r
        .reading_pages()
        .is_some_and(|(a, b)| (a..=b).contains(&page));
    let picked = r.picked.contains(&page);
    let size = book
        .size(page)
        .or(book.usual())
        .unwrap_or(super::spread::USUAL);
    let (w, h) = small(size, width - 4., height - 4.);
    let picture = match r.thumbs.get(id, book.size(page)) {
        Some(pixels) => el()
            .size(w, h)
            .pixels_fit(pixels, rune::SurfaceFit::Fill)
            .transition(transition(false)),
        None => el().size(w, h).fill(c.surface),
    };
    let number = (page + 1).to_string();
    let mut caption = row().w_full().h(CAPTION).gap(5.).center();
    for (kind, glyph) in [
        (MarkKind::Bookmark, &icons::BOOKMARK_ON),
        (MarkKind::Favourite, &icons::HEART_ON),
    ] {
        if r.is_marked(id, kind) {
            caption = caption.child(icon(glyph, 11.).color(c.accent_ink));
        }
    }
    caption = caption.child(label(
        number.clone(),
        figures(14., if here { 700. } else { 540. }),
        if here { c.accent_ink } else { c.ink2 },
    ));
    col()
        .key(format!("page-{page}"))
        .role("button")
        .label(t_args("page-number", &[("page", &number)]))
        .a11y_selected(here)
        .focusable(true)
        .w(width)
        .cursor(Cursor::Pointer)
        .hover_group()
        .child(
            el().size(width, height)
                .center()
                .child(
                    el().size(w + 4., h + 4.)
                        .padding(2.)
                        .radius(4.)
                        .fill(if here || picked { c.accent } else { c.line })
                        .child(picture.radius(2.)),
                )
                .children((!frame().mobile).then(|| {
                    el().absolute((width - w) / 2. + 4., (height - h) / 2. + 4.)
                        .group_opacity(if picked { 1. } else { 0. }, 1.)
                        .child(tick(
                            format!("pick-{page}"),
                            t("select"),
                            picked,
                            move |ui, on| {
                                act(ui, |r, _| r.pick(page, on));
                            },
                        ))
                })),
        )
        .child(caption)
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            let choose = tx.mods().cmd && !frame().mobile;
            act(ui, |r, ui| {
                if choose {
                    let on = !r.picked.contains(&page);
                    r.pick(page, on);
                } else {
                    r.set_panel(ui, tx, Some(Panel::Pages));
                    r.jump(ui, tx, r.chapter, Aim::Page(page));
                }
            });
        })
}
impl Reader {
    /// Choose a page to compare; the fifth takes the place of the first.
    fn pick(&mut self, page: u32, on: bool) {
        self.picked.retain(|p| *p != page);
        if on {
            if self.picked.len() == 4 {
                self.picked.remove(0);
            }
            self.picked.push(page);
        }
    }
}
