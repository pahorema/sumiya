//! Releases on a calendar: what came out, and what is likely to come.
use super::{UpdatesScreen, feed, read, screen};
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog},
    screens::{Ctx, library::trouble},
};
use rune::{Key, KeyEvent, ScrollSpec};
use std::collections::BTreeMap;
use sumiya_core::{CancellationToken, Day, Error, MangaId, Release};
use sumiya_i18n::{number, percent, t, t_args, weekday_short};
use sumiya_library::{CalendarDay, Prediction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Span {
    Month,
    Week,
}
/// A title on a day: its chapters that came out, or the guess that one will.
#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Out {
        id: MangaId,
        revision: i64,
        title: String,
        chapters: Vec<Release>,
    },
    Guess(Prediction),
}
impl Entry {
    fn id(&self) -> MangaId {
        match self {
            Self::Out { id, .. } => *id,
            Self::Guess(p) => p.manga,
        }
    }
    fn revision(&self) -> i64 {
        match self {
            Self::Out { revision, .. } => *revision,
            Self::Guess(p) => p.cover_revision,
        }
    }
    fn title(&self) -> &str {
        match self {
            Self::Out { title, .. } => title,
            Self::Guess(p) => &p.title,
        }
    }
    fn detail(&self) -> String {
        match self {
            Self::Out { chapters, .. } => match chapters.as_slice() {
                [one] => one.chapter_title.clone(),
                [first, .., last] => format!(
                    "{} · {}",
                    t_args("chapters-count", &[("count", &chapters.len().to_string())]),
                    feed::span(&last.chapter_title, &first.chapter_title)
                ),
                [] => String::new(),
            },
            Self::Guess(p) => t_args(
                "calendar-guess",
                &[
                    ("days", &p.every.to_string()),
                    ("sure", &percent(p.confidence)),
                ],
            ),
        }
    }
}
/// Titles once a day, those that came out first.
fn entries(day: CalendarDay) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for r in day.releases {
        let found = out.iter_mut().find_map(|e| match e {
            Entry::Out { id, chapters, .. } if *id == r.manga => Some(chapters),
            _ => None,
        });
        match found {
            Some(chapters) => chapters.push(r),
            None => out.push(Entry::Out {
                id: r.manga,
                revision: r.cover_revision,
                title: r.title.clone(),
                chapters: vec![r],
            }),
        }
    }
    let known: Vec<MangaId> = out.iter().map(Entry::id).collect();
    let mut expected = day.expected;
    // The surest first: often only a few fit.
    expected.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    out.extend(
        expected
            .into_iter()
            .filter(|p| !known.contains(&p.manga))
            .map(Entry::Guess),
    );
    out
}

pub struct Calendar {
    span: Span,
    /// A day of the month or of the week on show.
    at: Day,
    today: Day,
    days: BTreeMap<Day, Vec<Entry>>,
    /// What the days on show were asked for.
    range: Option<(Day, Day)>,
    failed: Option<Error>,
    asked: CancellationToken,
    busy: bool,
    place: Place,
}

/// The Monday a month begins to be drawn from, and how many weeks it touches.
fn month_grid(at: Day) -> (Day, usize) {
    let (y, m, _) = at.civil();
    let first = Day::from_civil(y, m, 1);
    let next = if m == 12 {
        Day::from_civil(y + 1, 1, 1)
    } else {
        Day::from_civil(y, m + 1, 1)
    };
    let monday = first.plus(-(first.weekday() as i32));
    (monday, ((next.0 - monday.0) as usize).div_ceil(7))
}
fn step_month(at: Day, by: i32) -> Day {
    let (y, m, _) = at.civil();
    let month = y * 12 + m as i32 - 1 + by;
    Day::from_civil(month.div_euclid(12), month.rem_euclid(12) as u32 + 1, 1)
}

impl Calendar {
    pub fn new(today: Day) -> Self {
        Self {
            span: Span::Month,
            at: today,
            today,
            days: BTreeMap::new(),
            range: None,
            failed: None,
            asked: CancellationToken::new(),
            busy: false,
            place: Place::default(),
        }
    }
    fn wanted(&self) -> (Day, Day) {
        match self.span {
            Span::Month => {
                let (monday, weeks) = month_grid(self.at);
                (monday, monday.plus(weeks as i32 * 7 - 1))
            }
            Span::Week => {
                let monday = self.at.plus(-(self.at.weekday() as i32));
                (monday, monday.plus(6))
            }
        }
    }
    pub fn load(&mut self, ui: &mut Ui, ctx: &Ctx) {
        self.asked.cancel();
        self.asked = ctx.scope.child_token();
        self.busy = true;
        let (from, to) = self.wanted();
        if self.range != Some((from, to)) {
            self.days.clear();
            self.range = None;
        }
        let (app, page) = (ui.app.clone(), ctx.page);
        ui.work(
            &self.asked,
            async move { app.calendar(from, to).await },
            move |ui, result, _| {
                ui.with_page::<UpdatesScreen, _>(page, |s, _| {
                    let c = &mut s.calendar;
                    c.busy = false;
                    match result {
                        Ok((today, days)) => {
                            c.failed = None;
                            c.today = today;
                            c.range = Some((from, to));
                            c.days = days.into_iter().map(|d| (d.day, entries(d))).collect();
                        }
                        Err(e) => c.failed = Some(e),
                    }
                });
            },
        );
    }
    fn go(&mut self, ui: &mut Ui, ctx: &Ctx, to: Day) {
        self.at = to;
        self.place.forget();
        self.load(ui, ctx);
    }
    fn turn(&mut self, ui: &mut Ui, ctx: &Ctx, by: i32) {
        let to = match self.span {
            Span::Month => step_month(self.at, by),
            Span::Week => self.at.plus(7 * by),
        };
        self.go(ui, ctx, to);
    }
    fn heading(&self) -> String {
        match self.span {
            Span::Month => feed::capital(&sumiya_i18n::month_year(self.at)),
            Span::Week => {
                let (from, to) = self.wanted();
                feed::days(from, to)
            }
        }
    }

    pub fn controls(&self) -> Vec<El> {
        let c = p();
        let turn = |key: &'static str, glyph, tip: &'static str, by: i32| {
            tool(key, glyph, t(tip), move |ui, _| {
                screen(ui, |s, ui| {
                    let ctx = s.ctx.clone();
                    s.calendar.turn(ui, &ctx, by);
                });
            })
        };
        vec![
            row()
                .gap(2.)
                .center_y()
                .child(turn("calendar-previous", &icons::PREV, "previous", -1))
                .child(turn("calendar-next", &icons::NEXT, "next", 1)),
            label(self.heading(), display(18., 600.), c.ink)
                .shrink()
                .wrap()
                .live_region(rune::LiveRegion::Polite),
            button("calendar-today", t("history-today"))
                .quiet()
                .on(|ui, _| {
                    screen(ui, |s, ui| {
                        let ctx = s.ctx.clone();
                        let today = s.calendar.today;
                        s.calendar.go(ui, &ctx, today);
                    });
                }),
            el().grow(1.).min_w(0.),
            legend(),
            segmented(
                "calendar-span",
                &[t("calendar-month"), t("calendar-week")],
                Some(usize::from(self.span == Span::Week)),
                88.,
                |ui, i| {
                    screen(ui, |s, ui| {
                        let ctx = s.ctx.clone();
                        let c = &mut s.calendar;
                        c.span = if i == 1 { Span::Week } else { Span::Month };
                        // From the month on show to the week of today, when it is in it.
                        if c.span == Span::Week
                            && c.at.civil().1 == c.today.civil().1
                            && c.at.civil().0 == c.today.civil().0
                        {
                            c.at = c.today;
                        }
                        let at = c.at;
                        c.go(ui, &ctx, at);
                    });
                },
            ),
        ]
    }

    pub fn view(&self, ui: &Ui, width: f32, g: f32) -> El {
        if let Some(e) = &self.failed {
            return trouble(e, g, |ui, _| {
                screen(ui, |s, ui| {
                    let ctx = s.ctx.clone();
                    s.calendar.load(ui, &ctx);
                });
            });
        }
        match self.span {
            Span::Month => self.month(ui, width, g),
            Span::Week => self.week(ui, g),
        }
    }

    fn month(&self, ui: &Ui, width: f32, g: f32) -> El {
        let c = p();
        let (monday, weeks) = month_grid(self.at);
        let month = self.at.civil().1;
        let text = frame().text;
        let head = (26. * text).round();
        let g = if frame().phone() {
            g.min(((room() - 7. * 48.) / 2.).max(0.))
        } else {
            g
        };
        let cell = (if frame().phone() {
            room() - 2. * g
        } else {
            width
        } / 7.)
            .floor();
        // The whole month fits the window when there is room for two titles a day.
        let above = BAR + 200.;
        let tall = ((frame().h - above - head) / weeks as f32)
            .floor()
            .max(if cell < 110. { 74. } else { 104. });
        let mut names = row().w_full().h(head).center_y().a11y_hidden();
        for day in 0..7 {
            names = names.child(
                row()
                    .w(cell)
                    .pl(if cell < 60. { 3. } else { 8. })
                    .child(label(weekday_short(day), figures(13., 520.), c.ink3)),
            );
        }
        let mut grid = col()
            .key("month")
            .role("grid")
            .label(self.heading())
            .w(cell * 7.)
            .directional_focus();
        for week in 0..weeks {
            let mut line = row().w_full().h(tall);
            for n in 0..7 {
                let day = monday.plus((week * 7 + n) as i32);
                let list = self.days.get(&day).map_or(&[][..], Vec::as_slice);
                line = line.child(self.cell(
                    ui,
                    day,
                    list,
                    (cell, tall),
                    day.civil().1 == month,
                    n == 6,
                    week + 1 == weeks,
                ));
            }
            grid = grid.child(line);
        }
        scroller_at(
            "calendar-scroll",
            &self.place,
            col().w_full().px(g).pb(28.).child(names).child(grid),
        )
    }
    fn cell(
        &self,
        ui: &Ui,
        day: Day,
        list: &[Entry],
        (w, h): (f32, f32),
        inside: bool,
        last: bool,
        bottom: bool,
    ) -> El {
        let c = p();
        let text = frame().text;
        let today = day == self.today;
        let out = list
            .iter()
            .filter(|e| matches!(e, Entry::Out { .. }))
            .count();
        let spoken = if list.is_empty() {
            format!(
                "{}, {}",
                sumiya_i18n::weekday_date(day),
                t("calendar-nothing")
            )
        } else {
            format!(
                "{}, {}",
                sumiya_i18n::weekday_date(day),
                t_args(
                    "calendar-day-count",
                    &[
                        ("out", &number(out as f64)),
                        ("expected", &number((list.len() - out) as f64))
                    ]
                )
            )
        };
        let mut face = col()
            .key(format!("cell-{}", day.0))
            .role("gridcell")
            .label(spoken)
            .size(w, h)
            .px(if w < 60. { 3. } else { 6. })
            .pt(5.)
            .gap(4.)
            .clip_rounded(0.)
            .border_sides(
                [
                    1.,
                    if last { 1. } else { 0. },
                    if bottom { 1. } else { 0. },
                    1.,
                ],
                c.line,
            )
            .fill(if inside {
                Color::TRANSPARENT
            } else {
                c.surface.alpha(0.45)
            });
        let mut date = row()
            .h((20. * text).round())
            .min_w((22. * text).round())
            .center()
            .radius(3.)
            .px(5.);
        if today {
            date = date.fill(c.accent);
        }
        let ink = if today {
            c.on_accent
        } else if inside {
            c.ink2
        } else {
            c.ink3
        };
        face = face.child(
            row().w_full().justify_between().center_y().child(
                date.child(
                    label(
                        day.civil().2.to_string(),
                        figures(14., if today { 700. } else { 560. }),
                        ink,
                    )
                    .nowrap(),
                ),
            ),
        );
        if list.is_empty() {
            return face;
        }
        // Covers when the names would not fit beside them.
        let slim = w < 110.;
        let line = (24. * text).round();
        let h_left = h - (20. * text).round() - 12.;
        let art = if slim { 18. } else { 16. };
        let fits = |room: f32| {
            if slim {
                ((w - 12. - room) / 22.).floor()
            } else {
                ((h_left - room) / (line + 3.)).floor()
            }
            .max(0.) as usize
        };
        let shown = if list.len() > fits(0.) {
            fits(if slim { 24. } else { 14. * text })
        } else {
            list.len()
        };
        let mut body = if slim {
            row().gap(4.)
        } else {
            col().w_full().gap(3.)
        };
        for entry in &list[..shown] {
            let guess = matches!(entry, Entry::Guess(_));
            let (cw, ch) = if slim { (art, 26.) } else { (art, line - 1.) };
            let mini = small(ui, entry, cw, ch);
            body = body.child(if slim {
                mini
            } else {
                row().w_full().h(line).gap(7.).center_y().child(mini).child(
                    label(
                        entry.title().to_owned(),
                        body_text(guess),
                        if guess { c.ink3 } else { c.ink },
                    )
                    .grow(1.)
                    .shrink()
                    .truncate(),
                )
            });
        }
        if list.len() > shown {
            body = body.child(
                row()
                    .h(if slim { 26. } else { (17. * text).round() })
                    .center_y()
                    .child(
                        label(
                            format!("+{}", number((list.len() - shown) as f64)),
                            figures(12.5, 560.),
                            c.ink3,
                        )
                        .nowrap(),
                    ),
            );
        }
        face.child(body)
            .role("button")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .hover(c.hover)
            .press(c.press)
            .on_press(move |ui: &mut Ui| show_day(ui, day))
    }

    fn week(&self, ui: &Ui, g: f32) -> El {
        let c = p();
        let (monday, _) = self.wanted();
        let mut page = col().w_full().px(g).pb(48.);
        for n in 0..7 {
            let day = monday.plus(n);
            let list = self.days.get(&day).map_or(&[][..], Vec::as_slice);
            let tail = if list.is_empty() {
                String::new()
            } else {
                t_args("titles-count", &[("count", &list.len().to_string())])
            };
            page = page
                .child(feed::day_line(day, self.today, tail, None).key(format!("week-{}", day.0)));
            if list.is_empty() {
                page = page.child(
                    row()
                        .w_full()
                        .h((42. * frame().text).round())
                        .pl(10.)
                        .center_y()
                        .child(label(
                            t(if self.busy {
                                "loading"
                            } else {
                                "calendar-nothing"
                            }),
                            body(12.5, 450.),
                            c.ink3,
                        )),
                );
            }
            // More than anyone reads through: the rest is behind the day itself.
            for (i, entry) in list.iter().take(WEEK).enumerate() {
                page = page.child(line(ui, entry, format!("week-{}-{i}", day.0)));
            }
            if list.len() > WEEK {
                page = page.child(
                    row().w_full().py(10.).child(
                        button(
                            format!("week-more-{}", day.0),
                            t_args(
                                "calendar-more",
                                &[("count", &(list.len() - WEEK).to_string())],
                            ),
                        )
                        .quiet()
                        .on(move |ui, _| show_day(ui, day)),
                    ),
                );
            }
        }
        scroller_at("week-scroll", &self.place, page)
    }

    pub fn key(&mut self, ui: &mut Ui, ctx: &Ctx, e: &KeyEvent, tx: &mut Tx) -> bool {
        if e.mods.cmd || e.mods.alt || tx.text_focused() {
            return false;
        }
        match &e.key {
            Key::PageUp => self.turn(ui, ctx, -1),
            Key::PageDown => self.turn(ui, ctx, 1),
            Key::Home => {
                let today = self.today;
                self.go(ui, ctx, today);
            }
            _ => return false,
        }
        true
    }
}
/// Titles of one day on the list of a week.
const WEEK: usize = 30;

fn body_text(guess: bool) -> TextStyle {
    body(12., if guess { 450. } else { 540. })
}
/// A tiny cover. A guess is only outlined, so that it is told apart without colours.
fn small(ui: &Ui, entry: &Entry, w: f32, h: f32) -> El {
    let c = p();
    let art = cover(
        ui.covers.get(entry.id(), entry.revision(), w),
        entry.title(),
        w,
        h,
    );
    if matches!(entry, Entry::Guess(_)) {
        return el().size(w, h).child(art.opacity(0.35)).child(
            el().absolute(0., 0.)
                .size(w, h)
                .radius(3.)
                .border(1., c.ink3)
                .border_dash(3., 2.)
                .a11y_hidden(),
        );
    }
    art
}
fn legend() -> El {
    let c = p();
    let one = |face: El, name: &str| {
        row()
            .gap(7.)
            .center_y()
            .child(face)
            .child(label(t(name), body(12., 480.), c.ink3).nowrap())
    };
    let out = el().size(10., 14.).radius(1.).fill(c.ink2);
    let guess = el()
        .size(10., 14.)
        .radius(1.)
        .border(1., c.ink3)
        .border_dash(3., 2.);
    row()
        .gap(14.)
        .center_y()
        .child(one(out, "calendar-out"))
        .child(one(guess, "calendar-expected"))
}
/// A title of one day on its own line.
fn line(ui: &Ui, entry: &Entry, key: String) -> El {
    let c = p();
    let guess = matches!(entry, Entry::Guess(_));
    let id = entry.id();
    let tall = feed::title_height() - 12.;
    let wide = (tall * 0.7).round();
    let mut face = row()
        .key(key.clone())
        .role("link")
        .label(format!("{}, {}", entry.title(), entry.detail()))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(feed::title_height())
        .pl(10.)
        .pr(6.)
        .gap(14.)
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .hover(c.hover)
        .hover_group()
        .child(small(ui, entry, wide, tall))
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .gap(4.)
                .child(
                    label(
                        entry.title().to_owned(),
                        body(14., 600.),
                        if guess { c.ink2 } else { c.ink },
                    )
                    .truncate(),
                )
                .child(label(entry.detail(), body(12.5, 450.), c.ink3).truncate()),
        );
    if let Entry::Out { chapters, .. } = entry
        && let Some(next) = chapters
            .iter()
            .rev()
            .find(|r| !r.finished)
            .or(chapters.last())
    {
        let chapter = next.chapter;
        face = face.child(reveal(
            key.clone(),
            [tool(
                format!("{key}-read"),
                &icons::PLAY,
                t("notify-read"),
                move |ui, tx| {
                    ui.overlays().dismiss_all();
                    read(ui, tx, chapter);
                },
            )],
        ));
    }
    face.on_press(move |ui: &mut Ui, tx: &mut Tx| {
        ui.overlays().dismiss_all();
        feed::open(ui, tx, Route::Manga(id));
    })
}

struct DayDialog(Day);
fn show_day(ui: &mut Ui, day: Day) {
    let any = ui
        .screen::<UpdatesScreen>()
        .is_some_and(|s| s.calendar.days.get(&day).is_some_and(|l| !l.is_empty()));
    if any {
        ui.overlays().show(DayDialog(day));
    }
}
impl Dialog for DayDialog {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let count = ui
            .screen::<UpdatesScreen>()
            .and_then(|s| s.calendar.days.get(&self.0))
            .map_or(0, Vec::len);
        let day = self.0;
        let of = move |ui: &Ui, i: usize| -> Option<Entry> {
            ui.screen::<UpdatesScreen>()?
                .calendar
                .days
                .get(&day)?
                .get(i)
                .cloned()
        };
        let height = (count as f32 * feed::title_height()).min(frame().h - 220.);
        let list = rows(
            count,
            feed::title_height(),
            (day.0, count),
            move |_, i| format!("entry-{}-{i}", day.0),
            move |ui, i| {
                of(ui, i).map_or_else(el, |e| line(ui, &e, format!("entry-{}-{i}", day.0)))
            },
        );
        let title = feed::capital(&sumiya_i18n::weekday_date(day));
        if frame().mobile {
            return crate::overlay::form("calendar-day", title.into(), list, None);
        }
        dialog(
            "calendar-day",
            title,
            600.,
            scrolling(
                col()
                    .key("day-list")
                    .w_full()
                    .h(height)
                    .scroll(ScrollSpec::default())
                    .child(list),
            )
            .w_full()
            .shrink(),
            vec![button("dismiss", t("close")).quiet().on(|ui, _| {
                ui.dismiss();
            })],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use sumiya_core::{ChapterId, Timestamp};

    #[test]
    fn months_begin_on_a_monday() {
        // February 2027 begins on a Monday and has four weeks.
        assert_eq!(
            month_grid(Day::from_civil(2027, 2, 14)),
            (Day::from_civil(2027, 2, 1), 4)
        );
        assert_eq!(
            month_grid(Day::from_civil(2026, 12, 31)),
            (Day::from_civil(2026, 11, 30), 5)
        );
        assert_eq!(
            month_grid(Day::from_civil(2026, 8, 1)),
            (Day::from_civil(2026, 7, 27), 6)
        );
        assert_eq!(
            step_month(Day::from_civil(2026, 1, 31), -1),
            Day::from_civil(2025, 12, 1)
        );
        assert_eq!(
            step_month(Day::from_civil(2026, 12, 31), 1),
            Day::from_civil(2027, 1, 1)
        );
    }
    #[test]
    fn a_title_is_there_once_a_day() {
        let release = |manga: i64, chapter: i64| Release {
            manga: MangaId(manga),
            chapter: ChapterId(chapter),
            title: format!("T{manga}"),
            chapter_title: format!("C{chapter}"),
            detected: Timestamp(0),
            uploaded: None,
            finished: false,
            offline: false,
            cover_revision: 0,
        };
        let guess = |manga: i64| Prediction {
            manga: MangaId(manga),
            title: format!("T{manga}"),
            cover_revision: 0,
            day: Day(1),
            every: 7,
            confidence: 0.8,
        };
        let list = entries(CalendarDay {
            day: Day(1),
            releases: vec![release(1, 3), release(2, 9), release(1, 2)],
            expected: vec![guess(2), guess(3)],
        });
        assert_eq!(list.iter().map(|e| e.id().0).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(matches!(&list[0], Entry::Out { chapters, .. } if chapters.len() == 2));
        assert!(matches!(&list[2], Entry::Guess(_)));
    }
    proptest! {
        #[test]
        fn a_grid_holds_its_month(d in -20_000..40_000i32) {
            let day = Day(d);
            let (monday, weeks) = month_grid(day);
            prop_assert_eq!(monday.weekday(), 0);
            prop_assert!((4..=6).contains(&weeks));
            prop_assert!(monday <= day && day.0 < monday.0 + weeks as i32 * 7);
        }
    }
}
