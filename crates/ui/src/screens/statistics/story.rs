//! A year, or a month, told back on cards that fill the window. The same cards are drawn
//! again at a fixed size when they are saved as pictures, so they are laid out by hand
//! from the room they get and never from the settings of the window.
use super::{StatisticsScreen, saved, screen};
use crate::{Ui, kit::*, screens::feed};
use rune::{Family, Key, KeyEvent, LineCap, Shape, SubtreeCaptureOptions};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use sumiya_core::{Day, NoticeLevel};
use sumiya_i18n::{duration, number, percent, t, t_args};
use sumiya_library::TitleTime;
use sumiya_services::statistics::{Period, Review};

/// Points of a saved picture, drawn twice as large: 1080 × 1350 pixels.
const SHEET: (f32, f32) = (540., 675.);
const DETAIL: f32 = 2.;
/// How long to wait for covers before drawing without them.
const PATIENCE: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Card {
    Opening,
    Time,
    Count,
    Title,
    Rhythm,
    Days,
    Genres,
    Rush,
    Endings,
    Whole,
}
/// The cards that have something true to say.
fn deck(r: &Review) -> Vec<Card> {
    let mut deck = vec![Card::Opening, Card::Time, Card::Count];
    if !r.titles.is_empty() {
        deck.push(Card::Title);
    }
    deck.push(Card::Rhythm);
    deck.push(Card::Days);
    if r.genres.len() >= 3 {
        deck.push(Card::Genres);
    }
    if r.binge.is_some() || r.longest.is_some() {
        deck.push(Card::Rush);
    }
    if !r.completed.is_empty() {
        deck.push(Card::Endings);
    }
    deck.push(Card::Whole);
    deck
}

/// The inks of a card. They belong to the drawing, not to the theme of the window; only
/// the spot colour is the reader's.
#[derive(Clone, Copy)]
struct Inks {
    ground: Color,
    ink: Color,
    soft: Color,
    faint: Color,
    spot: Color,
    on_spot: Color,
}
fn inks(card: Card) -> Inks {
    let c = p();
    let dark = Color::srgb(0x151829);
    let night = Inks {
        ground: dark,
        ink: Color::srgb(0xeeeadf),
        soft: Color::srgb(0xa7acc8),
        faint: Color::srgb(0x2c3250),
        // A colour chosen by the reader can be as dark as the card.
        spot: crate::theme::legible(c.accent, dark, 3.5),
        on_spot: c.on_accent,
    };
    match card {
        Card::Opening | Card::Rush => Inks {
            ground: c.accent,
            ink: c.on_accent,
            soft: c.on_accent.alpha(0.76),
            faint: c.on_accent.alpha(0.16),
            spot: c.on_accent,
            on_spot: c.accent,
        },
        Card::Count | Card::Genres => Inks {
            ground: Color::srgb(0xf5f5f1),
            ink: Color::srgb(0x181c3a),
            soft: Color::srgb(0x4b5078),
            faint: Color::srgb(0xd3d4dd),
            spot: Color::srgb(0x181c3a),
            on_spot: Color::srgb(0xf5f5f1),
        },
        _ => night,
    }
}

/// Room for a card: its size, the size of its writing, and what the controls cover.
#[derive(Clone, Copy)]
struct Area {
    w: f32,
    h: f32,
    /// One of the 540 parts of a sheet's width.
    u: f32,
    wide: bool,
    top: f32,
    /// How much finer than the window pictures have to be, for a card that is saved.
    fine: f32,
}
impl Area {
    fn new(w: f32, h: f32, top: f32) -> Self {
        let wide = w > h * 1.15;
        let free = h - top * 0.6;
        let u = if wide {
            (w / 1080.).min(free / 610.)
        } else {
            (w / SHEET.0).min(free / SHEET.1)
        };
        Self {
            w,
            h,
            u: u.clamp(0.45, 3.2),
            wide,
            top,
            fine: 1.,
        }
    }
    /// What `split` leaves to the picture beside or below words `words` units tall.
    fn room(&self, words: f32, share: f32) -> (f32, f32) {
        let inside = self.w - 2. * self.margin();
        if self.wide {
            (
                inside * share - 24. * self.u,
                self.h - self.top - 50. * self.u,
            )
        } else {
            (
                inside,
                self.h - self.top.max(44. * self.u) - (52. + 20. + words) * self.u,
            )
        }
    }
    fn margin(&self) -> f32 {
        if self.wide {
            (self.w * 0.07).max(40. * self.u)
        } else {
            40. * self.u
        }
    }
    fn headline(&self, text: &str, yearly: bool) -> TextStyle {
        let size = match (yearly, self.wide) {
            (true, true) => 330.,
            (true, false) => 236.,
            (false, true) => 170.,
            (false, false) => 104.,
        } * self.u;
        // The month and year may wrap, but each must fit in the font on this device.
        let width = rune::text::measure(text, &[], face(size, 700.), Some(0.)).0;
        let room = self.w - 2. * self.margin() - 2.;
        let size = if width > room {
            (size * room / width).floor().max(1.)
        } else {
            size
        };
        face(size, 700.).lh((size * 0.92).round())
    }
}
fn face(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
        .family(Family::Named("Bahnschrift"))
        .variations("'wdth' 78")
        .lh((size * 1.02).round())
}
fn plain(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).lh((size * 1.38).round())
}
fn write(text: impl Into<Cow<'static, str>>, style: TextStyle, ink: Color) -> El {
    label(text, style, ink)
}
/// A title in as large a size as its length allows.
fn name(text: &str, size: f32, ink: Color, lines: usize) -> El {
    let long = text.chars().count() as f32;
    let size = size * (22. / long.max(22.)).powf(0.42);
    write(text.to_owned(), face(size, 660.), ink)
        .w_full()
        .wrap()
        .max_lines(lines)
}

/// One dot for every day, larger the more was read: a screen tone made of a year.
fn tone(
    days: &[sumiya_library::ActivityDay],
    size: (f32, f32),
    ink: Color,
    spot: Option<(Day, Color)>,
) -> El {
    let count = days.len().max(1) as f32;
    let cols = (count * size.0 / size.1).sqrt().round().max(1.);
    let rows = (count / cols).ceil();
    let (dx, dy) = (size.0 / cols, size.1 / rows);
    let most = days.iter().map(|d| d.seconds).max().unwrap_or(0).max(1) as f32;
    let large = dx.min(dy) * 1.02;
    let mut shape = Shape::new();
    for (i, d) in days.iter().enumerate() {
        let (col, row) = (i as f32 % cols, (i as f32 / cols).floor());
        // Every other line is shifted by half a dot, as in print.
        let shift = if row as i32 % 2 == 1 { 0.25 } else { -0.25 };
        let at = [dx * (col + 0.5 + shift), dy * (row + 0.5)];
        let side = if d.seconds == 0 {
            large * 0.10
        } else {
            large * (0.26 + 0.74 * (d.seconds as f32 / most).sqrt())
        };
        let ink = spot
            .filter(|(day, _)| *day == d.day)
            .map_or(ink, |(_, c)| c);
        shape = shape.line(at, at, side, LineCap::Round, ink);
    }
    el().size(size.0, size.1).shape(shape).a11y_hidden()
}
/// Columns standing on the bottom edge.
fn columns_up(
    values: &[(String, u64)],
    size: (f32, f32),
    u: f32,
    inks: Inks,
    best: Option<usize>,
) -> El {
    let most = values.iter().map(|v| v.1).max().unwrap_or(0).max(1) as f32;
    let step = size.0 / values.len().max(1) as f32;
    let foot = if values.iter().any(|v| !v.0.is_empty()) {
        24. * u
    } else {
        0.
    };
    let mut area = el().size(size.0, size.1).a11y_hidden();
    for (i, (name, value)) in values.iter().enumerate() {
        let tall = ((size.1 - foot) * *value as f32 / most).max(2.);
        let on = Some(i) == best;
        area = area
            .child(
                el().absolute(step * i as f32 + step * 0.12, size.1 - foot - tall)
                    .size(step * 0.76, tall)
                    .fill(if on { inks.spot } else { inks.faint }),
            )
            .child(
                row()
                    .absolute(step * i as f32, size.1 - foot + 5. * u)
                    .size(step, foot - 5. * u)
                    .justify_center()
                    .child(
                        write(
                            name.clone(),
                            face(13. * u, if on { 700. } else { 500. }),
                            if on { inks.ink } else { inks.soft },
                        )
                        .nowrap(),
                    ),
            );
    }
    area
}
/// The quarter of the day with the most reading, how much of it, and its fullest hour.
fn best_part(hours: &[u64; 24]) -> (usize, u64, usize) {
    let sum = |part: usize| hours[part * 6..part * 6 + 6].iter().sum::<u64>();
    let part = (0..4).rev().max_by_key(|i| sum(*i)).unwrap_or(3);
    let hour = (part * 6..part * 6 + 6).rev().max_by_key(|h| hours[*h]);
    (part, sum(part), hour.unwrap_or(part * 6))
}
/// The hours of the day around a clock, with one of them in evidence.
fn dial(hours: &[u64; 24], best: usize, side: f32, inks: Inks) -> El {
    let most = hours.iter().copied().max().unwrap_or(0).max(1) as f32;
    let (middle, inner, outer) = (side / 2., side * 0.20, side * 0.47);
    let mut shape = Shape::new();
    for (h, value) in hours.iter().enumerate() {
        let angle = (h as f32 + 0.5) / 24. * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let (sin, cos) = angle.sin_cos();
        let reach = inner + (outer - inner) * (*value as f32 / most).max(0.02);
        let ink = if h == best { inks.spot } else { inks.soft };
        let thick = side * 0.045;
        shape = shape
            .line(
                [middle + cos * inner, middle + sin * inner],
                [middle + cos * outer, middle + sin * outer],
                thick,
                LineCap::Butt,
                inks.faint,
            )
            .line(
                [middle + cos * inner, middle + sin * inner],
                [middle + cos * reach, middle + sin * reach],
                thick,
                LineCap::Butt,
                ink,
            );
    }
    let mut face_of = el().size(side, side).shape(shape).a11y_hidden();
    for (text, x, y) in [
        ("0", 0.5, 0.5 - 0.145),
        ("6", 0.5 + 0.145, 0.5),
        ("12", 0.5, 0.5 + 0.145),
        ("18", 0.5 - 0.145, 0.5),
    ] {
        let box_side = side * 0.12;
        face_of = face_of.child(
            row()
                .absolute(side * x - box_side / 2., side * y - box_side / 2.)
                .size(box_side, box_side)
                .center()
                .child(write(text, face(side * 0.045, 560.), inks.soft).nowrap()),
        );
    }
    face_of
}

fn period_name(period: Period) -> String {
    match period {
        Period::Year(y) => y.to_string(),
        Period::Month(y, m) => feed::capital(&sumiya_i18n::month_year(Day::from_civil(y, m, 1))),
    }
}
/// The picture and the name of the application at the foot of every card.
fn foot(ui: &Ui, period: Period, a: Area, inks: Inks) -> El {
    let m = a.margin();
    let side = 28. * a.u;
    row()
        .absolute(m, a.h - 42. * a.u)
        .size(a.w - 2. * m, 28. * a.u)
        .center_y()
        .gap(8. * a.u)
        .child(ui.brand(side * a.fine).size(side, side))
        .child(write("Sumiya", face(15. * a.u, 680.), inks.ink).nowrap())
        .child(el().grow(1.))
        .child(write(period_name(period), face(14. * a.u, 520.), inks.soft).nowrap())
}
/// How many bands on top of each other to cut some weeks into, so that the squares of
/// their days are as large as they can be, and the room each square then has.
fn bands(weeks: usize, room: (f32, f32)) -> (usize, f32) {
    (1..=4)
        .map(|n| {
            // Seven days and a gap for every band but the last.
            let tall = room.1 / (n as f32 * 7.7 - 0.7);
            (n, tall.min(room.0 / weeks.div_ceil(n).max(1) as f32))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((1, 1.))
}
/// Hours and minutes apart, to be written in two sizes.
fn clock(seconds: u64) -> (String, String) {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours == 0 {
        return (
            number(minutes as f64),
            t_args("unit-minutes", &[("count", &minutes.to_string())]),
        );
    }
    let mut unit = t_args("unit-hours", &[("count", &hours.to_string())]);
    if hours < 100 && minutes > 0 {
        unit = format!(
            "{unit} {}",
            t_args("unit-and-minutes", &[("count", &minutes.to_string())])
        );
    }
    (number(hours as f64), unit)
}

struct Drawing<'a> {
    ui: &'a Ui,
    r: &'a Review,
    a: Area,
    k: Inks,
}
impl Drawing<'_> {
    fn yearly(&self) -> bool {
        matches!(self.r.period, Period::Year(_))
    }
    fn art(&self, x: &TitleTime, width: f32) -> El {
        let tall = (width * 1.45).round();
        let picture = x
            .manga
            .and_then(|id| self.ui.covers.get(id, x.cover_revision, width));
        if picture.is_some() {
            return cover(picture, &x.title, width, tall);
        }
        // A blank in the inks of the card instead of those of the theme.
        let initial: String = x
            .title
            .chars()
            .find(|c| c.is_alphanumeric())
            .map_or_else(String::new, |c| c.to_uppercase().collect());
        row()
            .size(width, tall)
            .radius(3.)
            .center()
            .fill(self.k.faint)
            .child(write(initial, face(width * 0.5, 650.), self.k.soft))
    }
    /// Text beside art on a wide card, above it on a tall one.
    fn split(&self, words: El, art: El, share: f32) -> El {
        let a = self.a;
        let m = a.margin();
        let inside = a.w - 2. * m;
        if a.wide {
            row()
                .size(a.w, a.h)
                .px(m)
                .pt(a.top)
                .pb(50. * a.u)
                .gap(48. * a.u)
                .center_y()
                .child(words.w(inside * (1. - share) - 24. * a.u))
                .child(row().w(inside * share - 24. * a.u).center().child(art))
        } else {
            col()
                .size(a.w, a.h)
                .px(m)
                .pt(a.top.max(44. * a.u))
                .pb(52. * a.u)
                .gap(20. * a.u)
                .child(words.w_full())
                .child(row().w_full().grow(1.).center().child(art))
        }
    }
    fn lead(&self, key: &str) -> El {
        write(t(key), plain(19. * self.a.u, 560.), self.k.soft)
            .w_full()
            .wrap()
    }
    fn say(&self, text: String) -> El {
        write(text, plain(17. * self.a.u, 500.), self.k.soft)
            .w_full()
            .wrap()
    }

    fn opening(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let (first, large) = match r.period {
            Period::Year(y) => (t("story-your-year"), y.to_string()),
            Period::Month(y, m) => (
                t("story-your-month"),
                format!("{} {y}", feed::capital(&sumiya_i18n::month_name(m))),
            ),
        };
        let style = a.headline(&large, self.yearly());
        // The dots keep clear of the controls above and of the lines below.
        let free = a.h - a.top - 112. * a.u;
        el().size(a.w, a.h)
            .child(tone(&r.days, (a.w, free), k.faint, None).absolute(0., a.top))
            .child(
                col()
                    .size(a.w, a.h)
                    .px(a.margin())
                    .pt(a.top)
                    .pb(70. * a.u)
                    .justify_end()
                    .child(write(first, face(40. * a.u, 600.), k.ink).nowrap())
                    .child(write(large, style, k.ink).w_full().wrap())
                    .child(
                        write(
                            t(if self.yearly() {
                                "story-dots-year"
                            } else {
                                "story-dots-month"
                            }),
                            plain(16. * a.u, 520.),
                            k.soft,
                        )
                        .w_full()
                        .wrap()
                        .pt(8. * a.u),
                    ),
            )
    }
    fn time(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let (figure, unit) = clock(r.totals.seconds);
        let mut words = col()
            .gap(4. * a.u)
            .child(self.lead("story-time-lead"))
            .child(
                write(
                    figure,
                    face(190. * a.u, 700.).lh((176. * a.u).round()),
                    k.spot,
                )
                .nowrap(),
            )
            .child(write(unit, face(40. * a.u, 600.), k.ink).w_full().wrap())
            .child(el().h(10. * a.u));
        let days = r.totals.seconds / 86_400;
        if days >= 2 {
            words =
                words.child(self.say(t_args("story-time-days", &[("count", &days.to_string())])));
        }
        if let Some(change) =
            super::period::change(r.totals.seconds as f64, r.before.seconds as f64)
        {
            words = words.child(self.say(t_args(
                "story-compared",
                &[
                    ("change", &change),
                    ("period", &period_name(r.period.previous())),
                ],
            )));
        }
        let values: Vec<(String, u64)> = if self.yearly() {
            r.months
                .iter()
                .map(|m| {
                    (
                        sumiya_i18n::month_short(m.month)
                            .chars()
                            .next()
                            .map(|c| c.to_uppercase().collect())
                            .unwrap_or_default(),
                        m.seconds,
                    )
                })
                .collect()
        } else {
            r.days
                .iter()
                .map(|d| {
                    (
                        if d.day.civil().2 % 5 == 0 {
                            d.day.civil().2.to_string()
                        } else {
                            String::new()
                        },
                        d.seconds,
                    )
                })
                .collect()
        };
        let best = (0..values.len())
            .rev()
            .max_by_key(|i| values[*i].1)
            .filter(|i| values[*i].1 > 0);
        let inside = a.w - 2. * a.margin();
        let size = if a.wide {
            (inside * 0.5 - 24. * a.u, 330. * a.u)
        } else {
            (inside, 200. * a.u)
        };
        self.split(words, columns_up(&values, size, a.u, k, best), 0.5)
    }
    fn count(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let now = &r.totals;
        let lines = [
            (now.chapters, "unit-chapters"),
            (now.pages.min(u32::MAX.into()) as u32, "unit-pages"),
            (now.volumes, "unit-volumes"),
            (now.titles, "unit-titles"),
            (now.active_days, "unit-days"),
            // With no title finished, this has no card of its own.
            (
                if r.completed.is_empty() {
                    r.discovered
                } else {
                    0
                },
                "story-discovered",
            ),
        ];
        let size = if lines.iter().filter(|x| x.0 > 0).count() > 5 {
            66.
        } else {
            78.
        };
        let mut list = col().w_full();
        for (i, (value, unit)) in lines.into_iter().filter(|x| x.0 > 0).enumerate() {
            list = list.child(
                row()
                    .w_full()
                    .py(7. * a.u)
                    .gap(14. * a.u)
                    .items_baseline()
                    .border_sides([if i == 0 { 0. } else { 1. }, 0., 0., 0.], k.faint)
                    .child(write(number(value.into()), face(size * a.u, 690.), k.ink).nowrap())
                    .child(
                        write(
                            t_args(unit, &[("count", &value.to_string())]),
                            face(26. * a.u, 540.),
                            k.soft,
                        )
                        .nowrap(),
                    ),
            );
        }
        let words = col()
            .gap(8. * a.u)
            .child(self.lead("story-count-lead"))
            .child(list);
        if a.wide {
            let side = 400. * a.u;
            return self.split(words, tone(&r.days, (side, side), k.ink, None), 0.45);
        }
        col()
            .size(a.w, a.h)
            .px(a.margin())
            .pt(a.top.max(44. * a.u))
            .pb(52. * a.u)
            .justify_center()
            .child(words)
    }
    fn title(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let Some(first) = r.titles.first() else {
            return el();
        };
        let mut words = col()
            .gap(7. * a.u)
            .child(self.lead(if self.yearly() {
                "story-title-year"
            } else {
                "story-title-month"
            }))
            .child(name(&first.title, 50. * a.u, k.ink, 3))
            .child(self.say(format!(
                "{} · {}",
                duration(first.seconds),
                t_args("chapters-count", &[("count", &first.chapters.to_string())])
            )));
        let mut rest = col().w_full().pt(12. * a.u);
        let shown = if a.wide { 4 } else { 3 };
        for (i, x) in r.titles.iter().enumerate().skip(1).take(shown) {
            let row_height = 50. * a.u;
            rest = rest.child(
                row()
                    .w_full()
                    .h(row_height)
                    .gap(12. * a.u)
                    .center_y()
                    .border_sides([1., 0., 0., 0.], k.faint)
                    .child(write(format!("{}", i + 1), face(22. * a.u, 650.), k.spot).w(20. * a.u))
                    .child(self.art(x, 25. * a.u))
                    .child(
                        write(x.title.clone(), plain(15. * a.u, 580.), k.ink)
                            .grow(1.)
                            .shrink()
                            .truncate(),
                    )
                    .child(write(duration(x.seconds), face(16. * a.u, 520.), k.soft).nowrap()),
            );
        }
        let width = if a.wide { 300. } else { 190. } * a.u;
        let art = self.art(first, width);
        if a.wide {
            return self.split(words.child(rest), art, 0.4);
        }
        words = col().gap(18. * a.u).child(
            row()
                .w_full()
                .gap(20. * a.u)
                .items_end()
                .child(art)
                .child(words.grow(1.).shrink()),
        );
        col()
            .size(a.w, a.h)
            .px(a.margin())
            .pt(a.top.max(44. * a.u))
            .pb(52. * a.u)
            .justify_center()
            .child(words.child(rest))
    }
    fn rhythm(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let (part, seconds, hour) = best_part(&r.hours);
        let share = seconds as f64 / r.totals.seconds.max(1) as f64;
        let day = (0..7).rev().max_by_key(|i| r.weekdays[*i]).unwrap_or(0);
        let words = col()
            .gap(8. * a.u)
            .child(self.lead("story-rhythm-lead"))
            .child(
                write(
                    t([
                        "story-night",
                        "story-morning",
                        "story-afternoon",
                        "story-evening",
                    ][part]),
                    face(64. * a.u, 690.),
                    k.ink,
                )
                .w_full()
                .wrap(),
            )
            .child(self.say(t_args(
                "story-rhythm-share",
                &[
                    ("part", &percent(share)),
                    ("from", &hour.to_string()),
                    ("to", &(hour + 1).to_string()),
                ],
            )))
            .child(self.say(t_args(
                "story-weekday",
                &[("weekday", &sumiya_i18n::weekday_name(day as u32))],
            )));
        let side = if a.wide { 430. } else { 350. } * a.u;
        self.split(words, dial(&r.hours, hour, side, k), 0.48)
    }
    fn days(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let run = &r.streak;
        let mut words = col().gap(6. * a.u).child(self.lead("story-streak-lead"));
        words = words.child(
            row()
                .gap(12. * a.u)
                .items_baseline()
                .child(write(number(run.longest.into()), face(130. * a.u, 700.), k.spot).nowrap())
                .child(
                    write(
                        t_args("story-streak-days", &[("count", &run.longest.to_string())]),
                        face(32. * a.u, 600.),
                        k.ink,
                    )
                    .nowrap(),
                ),
        );
        if let Some((from, to)) = run.longest_from.zip(run.longest_to).filter(|(a, b)| a != b) {
            words = words.child(self.say(feed::days(from, to)));
        }
        if let Some(best) = r.busiest_day {
            words = words.child(self.say(t_args(
                "story-busiest-day",
                &[
                    ("date", &sumiya_i18n::weekday_date(best.day)),
                    ("time", &duration(best.seconds)),
                ],
            )));
        }
        self.split(words, self.grid(a.room(224., 0.52)), 0.52)
    }
    /// A calendar that fits the room, with the longest run in the spot colour.
    fn grid(&self, room: (f32, f32)) -> El {
        let (k, r) = (self.k, self.r);
        let Some(first) = r.days.first().map(|d| d.day) else {
            return el();
        };
        let before = first.weekday() as usize;
        let weeks = (before + r.days.len()).div_ceil(7);
        let (bands, step) = bands(weeks, room);
        let across = weeks.div_ceil(bands);
        let step = step.min(56. * self.a.u);
        let cell = step * 0.84;
        let band = step * 7. + step * 0.7;
        let mut area = el()
            .size(step * across as f32, band * bands as f32 - step * 0.7)
            .a11y_hidden();
        let run = r.streak.longest_from.zip(r.streak.longest_to);
        for (i, d) in r.days.iter().enumerate() {
            let place = before + i;
            let (week, weekday) = (place / 7, place % 7);
            let on = run.is_some_and(|(a, b)| a <= d.day && d.day <= b);
            let fill = match d.intensity {
                _ if on => k.spot,
                0 => k.faint.alpha(0.55),
                n => k
                    .soft
                    .alpha([0.30, 0.5, 0.74, 1.][usize::from(n.min(4)) - 1]),
            };
            area = area.child(
                el().absolute(
                    step * (week % across) as f32,
                    band * (week / across) as f32 + step * weekday as f32,
                )
                .size(cell, cell)
                .radius((cell * 0.12).min(3.))
                .fill(fill),
            );
        }
        area
    }
    fn genres(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let most = r.genres[0].seconds.max(1) as f32;
        let inside = a.w - 2. * a.margin();
        let width = if a.wide {
            inside * 0.56 - 24. * a.u
        } else {
            inside
        };
        let mut bars = col().w(width).gap(9. * a.u);
        for (i, x) in r.genres.iter().take(if a.wide { 7 } else { 6 }).enumerate() {
            let tall = 40. * a.u;
            let long = (width * x.seconds as f32 / most).max(6.);
            // The name goes inside its bar when there is room for it.
            let name_width = x.label.chars().count() as f32 * 9.6 * a.u + 24. * a.u;
            let fits = long > name_width;
            let first = i == 0;
            let words = write(
                x.label.clone(),
                face(20. * a.u, 640.),
                if fits && first { k.on_spot } else { k.ink },
            )
            .nowrap();
            let shade = if first { k.spot } else { k.faint };
            let mut bar = row().h(tall).center_y().gap(10. * a.u);
            bar = if fits {
                bar.child(
                    row()
                        .w(long)
                        .h(tall)
                        .px(12. * a.u)
                        .center_y()
                        .radius(2.)
                        .fill(shade)
                        .child(words),
                )
            } else {
                bar.child(el().w(long).h(tall).radius(2.).fill(shade))
                    .child(words)
            };
            bars = bars.child(bar);
        }
        let mut words = col()
            .gap(6. * a.u)
            .child(self.lead(if self.yearly() {
                "story-genre-year"
            } else {
                "story-genre-month"
            }))
            .child(name(&r.genres[0].label, 62. * a.u, k.ink, 2));
        if let Some(author) = r.authors.first() {
            words = words.child(self.say(t_args(
                "story-author",
                &[("name", &author.label), ("time", &duration(author.seconds))],
            )));
        }
        self.split(words, bars, 0.56)
    }
    fn rush(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let mut words = col().gap(6. * a.u);
        let mut art = None;
        let (across, tall) = a.room(if r.binge.is_some() { 300. } else { 190. }, 0.36);
        let width = across.min(tall / 1.45).min(260. * a.u);
        if let Some(b) = &r.binge {
            words = words
                .child(self.lead("story-binge-lead"))
                .child(
                    row()
                        .gap(12. * a.u)
                        .items_baseline()
                        .child(
                            write(
                                number(b.title.chapters.into()),
                                face(150. * a.u, 700.).lh((140. * a.u).round()),
                                k.ink,
                            )
                            .nowrap(),
                        )
                        .child(
                            write(
                                t_args(
                                    "unit-chapters",
                                    &[("count", &b.title.chapters.to_string())],
                                ),
                                face(34. * a.u, 600.),
                                k.ink,
                            )
                            .nowrap(),
                        ),
                )
                .child(self.say(t_args(
                    "story-binge",
                    &[
                        ("title", &b.title.title),
                        ("date", &sumiya_i18n::day(b.day)),
                    ],
                )));
            art = Some(self.art(&b.title, width));
        }
        if let Some(x) = &r.longest {
            if r.binge.is_none() {
                words = words.child(self.lead("story-longest-lead")).child(
                    write(duration(x.seconds), face(84. * a.u, 700.), k.ink)
                        .w_full()
                        .wrap(),
                );
                art = Some(self.art(
                    &TitleTime {
                        manga: x.manga,
                        title: x.title.clone(),
                        cover_revision: x.cover_revision,
                        seconds: x.seconds,
                        pages: 0,
                        chapters: 0,
                    },
                    width,
                ));
            }
            let date = sumiya_i18n::date(x.started);
            let text = if r.binge.is_some() {
                t_args(
                    "story-longest",
                    &[
                        ("time", &duration(x.seconds)),
                        ("title", &x.title),
                        ("date", &date),
                    ],
                )
            } else {
                t_args("story-binge", &[("title", &x.title), ("date", &date)])
            };
            words = words.child(el().h(8. * a.u)).child(self.say(text));
        }
        self.split(words, art.unwrap_or_else(el), 0.36)
    }
    fn endings(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let mut words = col().gap(14. * a.u);
        let big = |value: u32, unit: &str, spot: bool| {
            col()
                .child(
                    write(
                        number(value.into()),
                        face(112. * a.u, 700.).lh((104. * a.u).round()),
                        if spot { k.spot } else { k.ink },
                    )
                    .nowrap(),
                )
                .child(
                    write(
                        t_args(unit, &[("count", &value.to_string())]),
                        face(26. * a.u, 580.),
                        k.soft,
                    )
                    .nowrap(),
                )
        };
        if r.discovered > 0 {
            words = words.child(big(r.discovered, "story-discovered", false));
        }
        if !r.completed.is_empty() {
            words = words.child(big(r.completed.len() as u32, "story-completed", true));
        }
        let shown = &r.completed[..r.completed.len().min(6)];
        let rows = shown.len().div_ceil(3) as f32;
        let (across, tall) = a.room(if r.discovered > 0 { 300. } else { 150. }, 0.46);
        let gap = 14. * a.u;
        let width = ((across + gap) / 3. - gap)
            .min(((tall + gap) / rows - gap) / 1.45)
            .min(130. * a.u);
        let mut shelf = row()
            .w((width + 14. * a.u) * 3.)
            .gaps(14. * a.u, 14. * a.u)
            .flex_wrap();
        for x in shown {
            shelf = shelf.child(self.art(x, width));
        }
        self.split(words, shelf, 0.46)
    }
    fn whole(&self) -> El {
        let (a, k, r) = (self.a, self.k, self.r);
        let now = &r.totals;
        let fact = |value: String, unit: String| {
            col()
                .gap(1.)
                .child(write(value, face(38. * a.u, 680.), k.ink).nowrap())
                .child(write(unit, plain(13. * a.u, 500.), k.soft).nowrap())
        };
        let (figure, unit) = clock(now.seconds);
        let facts = row()
            .w_full()
            .gaps(12. * a.u, 26. * a.u)
            .flex_wrap()
            .child(fact(
                number(now.chapters.into()),
                t_args("unit-chapters", &[("count", &now.chapters.to_string())]),
            ))
            .child(fact(
                number(now.pages as f64),
                t_args("unit-pages", &[("count", &now.pages.to_string())]),
            ))
            .child(fact(
                number(now.titles.into()),
                t_args("unit-titles", &[("count", &now.titles.to_string())]),
            ))
            .child(fact(
                number(r.streak.longest.into()),
                t_args(
                    "story-streak-days",
                    &[("count", &r.streak.longest.to_string())],
                ),
            ));
        let mut words = col()
            .gap(4. * a.u)
            .child(write(period_name(r.period), face(32. * a.u, 620.), k.soft).nowrap())
            .child(
                row()
                    .gap(10. * a.u)
                    .items_baseline()
                    .child(write(figure, face(112. * a.u, 700.), k.spot).nowrap())
                    .child(write(unit, face(28. * a.u, 580.), k.ink).nowrap()),
            )
            .child(el().h(6. * a.u))
            .child(facts);
        if let Some(genre) = r.genres.first() {
            words = words
                .child(el().h(8. * a.u))
                .child(self.say(t_args("story-genre-line", &[("name", &genre.label)])));
        }
        let width = if a.wide { 128. } else { 132. } * a.u;
        let mut shelf = row().gap(16. * a.u).items_start();
        for x in r.titles.iter().take(3) {
            shelf = shelf.child(
                col()
                    .w(width)
                    .gap(8. * a.u)
                    .child(self.art(x, width))
                    .child(
                        write(x.title.clone(), plain(12.5 * a.u, 560.), k.ink)
                            .w_full()
                            .wrap()
                            .max_lines(2),
                    ),
            );
        }
        self.split(words, shelf, 0.48)
    }
    fn draw(&self, card: Card) -> El {
        let content = match card {
            Card::Opening => self.opening(),
            Card::Time => self.time(),
            Card::Count => self.count(),
            Card::Title => self.title(),
            Card::Rhythm => self.rhythm(),
            Card::Days => self.days(),
            Card::Genres => self.genres(),
            Card::Rush => self.rush(),
            Card::Endings => self.endings(),
            Card::Whole => self.whole(),
        };
        el().size(self.a.w, self.a.h)
            .fill(self.k.ground)
            .clip_rounded(0.)
            .child(content.absolute(0., 0.))
            .child(foot(self.ui, self.r.period, self.a, self.k))
    }
}
fn draw(ui: &Ui, r: &Review, card: Card, area: Area) -> El {
    Drawing {
        ui,
        r,
        a: area,
        k: inks(card),
    }
    .draw(card)
}

/// Pictures being made.
enum Job {
    /// One card, into this file or into the clipboard.
    One(Card, Option<PathBuf>),
    /// Every card into a folder, the next one first.
    Each(Vec<Card>, PathBuf, usize),
    /// All of them on one long sheet.
    Tall(PathBuf),
}
struct Making {
    job: Job,
    since: Instant,
    /// The picture has been asked for.
    shot: bool,
}
pub enum Used {
    Yes,
    No,
    Close,
}

pub struct Story {
    pub period: Period,
    review: Option<Review>,
    deck: Vec<Card>,
    at: usize,
    /// The last step went forward.
    ahead: bool,
    making: Option<Making>,
    /// Covers the drawing still waits for, seen while building it.
    waiting: std::cell::Cell<bool>,
}
impl Story {
    pub fn new(period: Period) -> Self {
        Self {
            period,
            review: None,
            deck: Vec::new(),
            at: 0,
            ahead: true,
            making: None,
            waiting: std::cell::Cell::new(false),
        }
    }
    pub fn fill(&mut self, review: Review) {
        self.deck = if review.is_thin() {
            Vec::new()
        } else {
            deck(&review)
        };
        self.review = Some(review);
    }
    pub(super) fn bar_scheme(&self) -> Option<rune::ColorScheme> {
        let ground = inks(*self.deck.get(self.at)?).ground;
        Some(if ground.luminance() > 0.18 {
            rune::ColorScheme::Light
        } else {
            rune::ColorScheme::Dark
        })
    }
    fn go(&mut self, to: usize) {
        if to < self.deck.len() {
            self.ahead = to >= self.at;
            self.at = to;
        }
    }
    fn step(&mut self, by: isize) {
        if let Some(to) = self.at.checked_add_signed(by) {
            self.go(to);
        }
    }
    pub fn key(&mut self, e: &KeyEvent) -> Used {
        match &e.key {
            Key::Escape => return Used::Close,
            Key::Right | Key::PageDown | Key::Down => self.step(1),
            Key::Left | Key::PageUp | Key::Up => self.step(-1),
            Key::Text(k) if k == " " => self.step(1),
            Key::Home => self.go(0),
            Key::End => self.go(self.deck.len().saturating_sub(1)),
            _ => return Used::No,
        }
        Used::Yes
    }

    // ── Making pictures ──────────────────────────────────────────────────────────────
    fn make(&mut self, job: Job) {
        self.making = Some(Making {
            job,
            since: Instant::now(),
            shot: false,
        });
    }
    /// The sheet being drawn for a picture, outside the window.
    fn sheet(&self, ui: &Ui) -> Option<El> {
        let making = self.making.as_ref()?;
        let review = self.review.as_ref()?;
        let area = Area {
            fine: DETAIL / frame().scale,
            ..Area::new(SHEET.0, SHEET.1, 0.)
        };
        let cards: Vec<Card> = match &making.job {
            Job::One(card, _) => vec![*card],
            Job::Each(left, ..) => left.first().copied().into_iter().collect(),
            Job::Tall(_) => self.deck.clone(),
        };
        let sheet = col()
            .key("story-sheet")
            .size(SHEET.0, SHEET.1 * cards.len() as f32)
            .children(cards.into_iter().map(|card| draw(ui, review, card, area)));
        self.waiting.set(ui.covers.expecting());
        Some(
            el().absolute(0., 0.)
                .size(1., 1.)
                .clip_rounded(0.)
                .inert()
                .a11y_hidden()
                .child(sheet.absolute(0., 0.)),
        )
    }
    pub fn tick(&mut self, _: &mut Ui, tx: &mut Tx) -> bool {
        let Some(making) = &mut self.making else {
            return false;
        };
        if making.shot {
            return false;
        }
        // The first frame asks for the covers, later ones show them.
        let age = making.since.elapsed();
        if age < Duration::from_millis(120) || (self.waiting.get() && age < PATIENCE) {
            tx.wake_after(Duration::from_millis(60));
            return true;
        }
        making.shot = true;
        tx.capture_subtree_with(
            "story-sheet",
            SubtreeCaptureOptions::new().scale(DETAIL),
            |ui: &mut Ui, result, tx| {
                let mut found = None;
                screen(ui, |s, _| {
                    found = s.story.as_mut().and_then(|x| x.making.take())
                });
                let Some(making) = found else { return };
                let pixels = match result {
                    Ok(pixels) => pixels,
                    Err(e) => {
                        tracing::warn!("drawing a card: {e}");
                        ui.overlays()
                            .toast(NoticeLevel::Error, t("story-save-failed"));
                        return;
                    }
                };
                finish(ui, tx, making.job, &pixels);
            },
        );
        true
    }

    // ── On screen ────────────────────────────────────────────────────────────────────
    pub fn view(&self, ui: &Ui, cx: &mut Cx<Ui>) -> El {
        let f = frame();
        let bar = touch(crate::reader::top(), f.safe[0] + 56.);
        let Some(review) = &self.review else {
            let c = p();
            return el()
                .w_full()
                .h_full()
                .fill(c.bg)
                .center()
                .child(spinner(26., c.ink3))
                .child(leave(c.ink));
        };
        let Some(&card) = self.deck.get(self.at) else {
            let c = p();
            return el()
                .w_full()
                .h_full()
                .fill(c.bg)
                .child(col().size(f.w, f.h).px(gutter(700.)).child(empty(
                    t("year-too-little"),
                    t("story-too-little-hint"),
                    vec![
                            button("story-leave", t("close"))
                                .on(|ui, _| screen(ui, |s, _| s.story = None)),
                        ],
                    false,
                )))
                .child(leave(c.ink));
        };
        let k = inks(card);
        cx.caption_color(k.ink);
        let area = Area::new(f.w, f.h - f.safe[2], bar + touch(26., 48.));
        let face = draw(ui, review, card, area)
            .key(format!("card-{}", self.at))
            .role("img")
            .label(self.spoken(card, review))
            .transition(if f.motion {
                from_side()
            } else {
                rune::Transition::none()
            });
        let zone = |key: &'static str, name: &str, from: f32, width: f32, by: isize, on: bool| {
            let area = el()
                .key(key)
                .absolute(from, area.top)
                .size(width, area.h - area.top);
            if on {
                area.role("button")
                    .label(t(name))
                    .cursor(Cursor::Pointer)
                    .on_press(move |ui: &mut Ui| {
                        screen(ui, |s, _| {
                            if let Some(story) = &mut s.story {
                                story.step(by);
                            }
                        });
                    })
            } else {
                area
            }
        };
        let last = self.at + 1 == self.deck.len();
        let mut stage = el()
            .key("story")
            .w_full()
            .h_full()
            .fill(k.ground)
            .child(face)
            .child(zone(
                "story-back",
                "previous",
                0.,
                f.w * 0.3,
                -1,
                self.at > 0,
            ))
            .child(zone("story-ahead", "next", f.w * 0.3, f.w * 0.7, 1, !last))
            .child(self.ticks(k, bar))
            .child(leave(k.ink))
            .child(self.actions(ui, k));
        if let Some(sheet) = self.sheet(ui) {
            stage = stage.child(sheet);
        }
        stage
    }
    /// Where one is among the cards.
    fn ticks(&self, k: Inks, top: f32) -> El {
        let f = frame();
        if f.mobile {
            let count = self.deck.len();
            return row()
                .key("story-position")
                .role("slider")
                .label(t("story-cards"))
                .range_value((self.at + 1) as f64, 1., count as f64)
                .range_step(1.)
                .focusable(true)
                .absolute(24. + f.safe[3], top)
                .size(f.w - 48. - f.safe[1] - f.safe[3], 48.)
                .gap(6.)
                .center_y()
                .children((0..count).map(|i| {
                    el().grow(1.)
                        .h(if i == self.at { 4. } else { 2. })
                        .radius(1.)
                        .fill(if i <= self.at {
                            k.ink
                        } else {
                            k.ink.alpha(0.28)
                        })
                }))
                .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                    if let Some(at) = tx.press_point() {
                        let to = ((at.x / at.w * count as f32) as usize).min(count - 1);
                        screen(ui, |s, _| {
                            if let Some(story) = &mut s.story {
                                story.go(to);
                            }
                        });
                    }
                })
                .on_step(|ui: &mut Ui, by, _| {
                    screen(ui, |s, _| {
                        if let Some(story) = &mut s.story {
                            story.step(by as isize);
                        }
                    })
                });
        }
        let mut line = row()
            .absolute(24., top + 2.)
            .size(f.w - 48., 16.)
            .gap(6.)
            .center_y()
            .role("tablist")
            .label(t("story-cards"));
        for i in 0..self.deck.len() {
            let on = i <= self.at;
            line = line.child(
                row()
                    .key(format!("story-tick-{i}"))
                    .role("tab")
                    .label(t_args(
                        "of-total",
                        &[
                            ("done", &(i + 1).to_string()),
                            ("total", &self.deck.len().to_string()),
                        ],
                    ))
                    .a11y_selected(i == self.at)
                    .focusable(true)
                    .grow(1.)
                    .h(16.)
                    .center_y()
                    .cursor(Cursor::Pointer)
                    .child(
                        el().w_full()
                            .h(if i == self.at { 4. } else { 2. })
                            .radius(1.)
                            .fill(if on { k.ink } else { k.ink.alpha(0.28) }),
                    )
                    .on_press(move |ui: &mut Ui| {
                        screen(ui, |s, _| {
                            if let Some(story) = &mut s.story {
                                story.go(i);
                            }
                        });
                    }),
            );
        }
        line
    }
    fn actions(&self, ui: &Ui, k: Inks) -> El {
        use crate::overlay::{self, Item};
        let making = self.making.is_some();
        overlay::menu(
            ui,
            "story-save",
            Align::Start,
            vec![
                Item::new("story-save-one", t("story-save-one"), |ui, tx| {
                    ask_file(ui, tx, false)
                })
                .glyph(&icons::EXPORT),
                Item::new("story-copy", t("story-copy"), |ui, _| {
                    screen(ui, |s, _| {
                        if let Some((story, card)) = s
                            .story
                            .as_mut()
                            .and_then(|x| x.deck.get(x.at).copied().map(|c| (x, c)))
                        {
                            story.make(Job::One(card, None));
                        }
                    });
                })
                .glyph(&icons::COPY),
                Item::rule(),
                Item::new("story-save-each", t("story-save-each"), ask_folder)
                    .glyph(&icons::FOLDER),
                Item::new("story-save-tall", t("story-save-tall"), |ui, tx| {
                    ask_file(ui, tx, true)
                })
                .glyph(&icons::PAGE_STRIP),
            ],
        );
        let height = touch(34., 48.);
        row()
            .key("story-save")
            .role("button")
            .label(t("save"))
            .has_popup(rune::HasPopup::Menu)
            .focusable(true)
            .no_window_drag()
            .absolute(frame().safe[3] + 14. + height + 8., 8. + frame().safe[0])
            .press(k.ink.alpha(0.18))
            .h(height)
            .px(12.)
            .gap(8.)
            .center_y()
            .radius(4.)
            .hover(k.ink.alpha(0.12))
            .cursor(Cursor::Pointer)
            .child(if making {
                spinner(16., k.ink)
            } else {
                icon(&icons::EXPORT, 16.).color(k.ink)
            })
            .child(label(t("save"), body(13., 620.), k.ink).nowrap())
            .on_press(|ui: &mut Ui| ui.overlays().toggle("story-save"))
    }
    fn spoken(&self, card: Card, r: &Review) -> String {
        let now = &r.totals;
        let head = period_name(r.period);
        let text = match card {
            Card::Opening => String::new(),
            Card::Time => duration(now.seconds),
            Card::Count | Card::Whole => super::told(now.seconds, now.chapters, now.pages),
            Card::Title => r
                .titles
                .first()
                .map(|x| x.title.clone())
                .unwrap_or_default(),
            Card::Rhythm => t("story-rhythm-lead").into_owned(),
            Card::Days => format!(
                "{} {}",
                r.streak.longest,
                t_args(
                    "story-streak-days",
                    &[("count", &r.streak.longest.to_string())]
                )
            ),
            Card::Genres => r
                .genres
                .iter()
                .take(5)
                .map(|g| g.label.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            Card::Rush => r
                .binge
                .as_ref()
                .map(|b| b.title.title.clone())
                .unwrap_or_default(),
            Card::Endings => r
                .completed
                .iter()
                .take(6)
                .map(|x| x.title.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        };
        if text.is_empty() {
            head
        } else {
            format!("{head}. {text}")
        }
    }
}
fn leave(ink: Color) -> El {
    row()
        .key("story-close")
        .role("button")
        .label(t("close"))
        .help(t("close"))
        .focusable(true)
        .no_window_drag()
        .absolute(14. + frame().safe[3], 8. + frame().safe[0])
        .size(touch(34., 48.), touch(34., 48.))
        .press(ink.alpha(0.18))
        .center()
        .radius(4.)
        .hover(ink.alpha(0.12))
        .cursor(Cursor::Pointer)
        .child(icon(&icons::CLOSE, 18.).color(ink))
        .on_press(|ui: &mut Ui| screen(ui, |s, _| s.story = None))
}

fn file_name(period: Period, card: Option<usize>) -> String {
    let base = match period {
        Period::Year(y) => format!("Sumiya {y}"),
        Period::Month(y, m) => format!("Sumiya {y}-{m:02}"),
    };
    card.map_or_else(
        || format!("{base}.png"),
        |i| format!("{base} {:02}.png", i + 1),
    )
}
fn ask_file(ui: &mut Ui, tx: &mut Tx, tall: bool) {
    let Some((period, at)) = ui
        .screen::<StatisticsScreen>()
        .and_then(|s| s.story.as_ref())
        .map(|x| (x.period, x.at))
    else {
        return;
    };
    let name = file_name(period, (!tall).then_some(at));
    let options = rune::FileDialogOptions {
        file_name: Some(name),
        ..crate::files::options("year-save")
    };
    let options = options.filter("PNG", &["png"]);
    crate::system::ask_save(ui, tx, options, move |ui, path, _| {
        screen(ui, |s, _| {
            if let Some(story) = &mut s.story {
                let card = story.deck.get(at).copied();
                match card.filter(|_| !tall) {
                    Some(card) => story.make(Job::One(card, Some(path))),
                    None => story.make(Job::Tall(path)),
                }
            }
        });
    });
}
fn ask_folder(ui: &mut Ui, tx: &mut Tx) {
    let options = crate::files::options("story-save-each");
    crate::system::ask_save_folder(ui, tx, options, |ui, folder, _| {
        screen(ui, |s, _| {
            if let Some(story) = &mut s.story {
                let deck = story.deck.clone();
                story.make(Job::Each(deck, folder, 0));
            }
        });
    });
}
/// A picture is here: put it where it was wanted, and go on with the next one.
fn finish(ui: &mut Ui, tx: &mut Tx, job: Job, pixels: &rune::Pixels) {
    let size = pixels.size();
    let app = ui.app.clone();
    match job {
        Job::One(_, None) => {
            let picture = sumiya_core::Picture::inspect(size.0, size.1, pixels.rgba());
            match picture {
                Ok(picture) => tx.copy_image(&ui.covers.image(picture)),
                Err(e) => return ui.report(&e),
            }
            ui.overlays().toast(NoticeLevel::Success, t("copied"));
        }
        Job::One(_, Some(path)) | Job::Tall(path) => {
            let (data, shown) = (pixels.rgba(), path.clone());
            ui.act(
                async move { app.save_picture(path, size, data).await },
                move |ui, (), _| saved(ui, shown),
            );
        }
        Job::Each(mut left, folder, done) => {
            let period = ui
                .screen::<StatisticsScreen>()
                .and_then(|s| s.story.as_ref())
                .map(|x| x.period);
            let Some(period) = period else { return };
            left.remove(0);
            let path = folder.join(file_name(period, Some(done)));
            let data = pixels.rgba();
            ui.act(
                async move { app.save_picture(path, size, data).await },
                move |ui, (), _| {
                    if left.is_empty() {
                        let text =
                            t_args("story-saved-each", &[("count", &(done + 1).to_string())]);
                        return crate::system::saved(ui, folder, |ui, folder| {
                            crate::system::written(ui, text, folder)
                        });
                    }
                    screen(ui, |s, _| {
                        if let Some(story) = &mut s.story {
                            story.make(Job::Each(left, folder, done + 1));
                        }
                    });
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_library::{ActivityDay, Share, Streaks, Totals};

    fn review() -> Review {
        Review {
            period: Period::Year(2026),
            totals: Totals {
                seconds: 90_000,
                active_days: 40,
                chapters: 90,
                ..Totals::default()
            },
            before: Totals::default(),
            days: vec![ActivityDay {
                day: Day(1),
                seconds: 60,
                pages: 1,
                chapters: 0,
                intensity: 1,
            }],
            months: Vec::new(),
            hours: [0; 24],
            weekdays: [0; 7],
            titles: Vec::new(),
            genres: Vec::new(),
            authors: Vec::new(),
            busiest_day: None,
            busiest_month: None,
            longest: None,
            binge: None,
            streak: Streaks::default(),
            discovered: 0,
            completed: Vec::new(),
        }
    }
    fn phone_story(test: impl FnOnce(&mut rune::Runtime<Ui>)) {
        let _turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let app =
            sumiya_services::App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let mut phone = rune::Runtime::new(
            Ui::new(app.clone(), crate::Route::Settings(None), true),
            |ui, cx| {
                crate::theme::set(ui, cx, true);
                on_phone([32., 0., 48., 0.], || {
                    let mut story = Story::new(Period::Year(2026));
                    story.fill(review());
                    story.view(ui, cx).children(crate::overlay::layers(ui, cx))
                })
            },
            (412., 915.),
            rune::Env::new(true, 1.),
        );
        phone.frame(1. / 60.);
        test(&mut phone);
        app.shutdown();
    }
    #[test]
    fn save_and_close_sit_side_by_side_below_the_phone_status_bar() {
        phone_story(|phone| {
            let elements = phone.elements();
            let rect = |key| {
                elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect
            };
            let [left, top, width, height] = rect("story-close");
            let [x, y, _, h] = rect("story-save");
            assert!(x > left + width);
            assert!(y >= 32. && y == top);
            assert!(h >= 44. && h == height);
        });
    }
    #[test]
    fn the_signature_and_last_save_option_clear_the_navigation_bar() {
        phone_story(|phone| {
            let signature = phone
                .elements()
                .into_iter()
                .find(|e| e.text.as_deref() == Some("Sumiya"))
                .unwrap();
            assert!(signature.rect[1] + signature.rect[3] <= 915. - 48.);
            phone.click("story-save");
            phone.settle_all();
            phone.frame(1. / 60.);
            let last = phone
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("story-save-tall"))
                .unwrap();
            assert!(last.rect[1] + last.rect[3] <= 915. - 48.);
        });
    }
    #[test]
    fn the_fullest_hour_belongs_to_the_part_of_the_day_that_is_named() {
        let mut hours = [0; 24];
        hours[6] = 50;
        hours[19] = 40;
        hours[21] = 30;
        assert_eq!(best_part(&hours), (3, 70, 19));
    }
    #[test]
    fn system_bars_follow_the_card_then_return_to_the_theme() {
        use crate::state::Screen;
        use rune::ColorScheme;

        crate::test_window(crate::Route::Statistics, |window| {
            let mut story = Story::new(Period::Year(2026));
            story.fill(review());
            story.go(1);
            let page = window.state.screen_mut::<StatisticsScreen>().unwrap();
            page.story = Some(story);
            assert_eq!(page.bar_scheme(), Some(ColorScheme::Dark));
            let press = |key| KeyEvent {
                key,
                mods: rune::Mods::NONE,
            };
            window.update(|ui, tx| {
                crate::key(ui, &press(Key::Right), tx);
                let page = ui.screen::<StatisticsScreen>().unwrap();
                assert_eq!(page.bar_scheme(), Some(ColorScheme::Light));
                crate::key(ui, &press(Key::Escape), tx);
                let page = ui.screen::<StatisticsScreen>().unwrap();
                assert_eq!(page.bar_scheme(), None);
            });
        });
    }
    #[test]
    fn every_month_and_year_fit_between_the_margins_on_screen_and_on_paper() {
        for tag in ["en", "it"] {
            let _turn = crate::speak(tag);
            for area in [Area::new(412., 867., 110.), Area::new(SHEET.0, SHEET.1, 0.)] {
                let room = area.w - 2. * area.margin();
                for month in 0..=12 {
                    let text = if month == 0 {
                        "2026".to_owned()
                    } else {
                        format!("{} 2026", feed::capital(&sumiya_i18n::month_name(month)))
                    };
                    let style = area.headline(&text, month == 0);
                    for word in text.split_whitespace() {
                        let width = rune::text::measure(word, &[], style, None).0;
                        assert!(width <= room, "{word}: {width} exceeds {room}");
                    }
                }
            }
        }
    }
    #[test]
    fn a_calendar_fits_whatever_the_shape_of_the_card() {
        for (weeks, room, least) in [
            (53, (460., 335.), 16.),
            (53, (800., 200.), 14.),
            (53, (300., 900.), 16.),
            (5, (400., 300.), 40.),
        ] {
            let (n, step) = bands(weeks, room);
            assert!(
                step >= least,
                "{weeks} weeks in {room:?}: {n} bands of {step}"
            );
            assert!(step * weeks.div_ceil(n) as f32 <= room.0 + 0.01);
            assert!(step * (n as f32 * 7.7 - 0.7) <= room.1 + 0.01);
        }
    }
    #[test]
    fn a_card_needs_something_to_say() {
        let mut r = review();
        assert_eq!(
            deck(&r),
            [
                Card::Opening,
                Card::Time,
                Card::Count,
                Card::Rhythm,
                Card::Days,
                Card::Whole
            ]
        );
        r.discovered = 3;
        r.genres = vec![
            Share {
                key: "a".into(),
                label: "A".into(),
                seconds: 9,
                titles: 1
            };
            3
        ];
        assert!(deck(&r).contains(&Card::Genres));
        // Without a title that was finished there is nothing to show on that card.
        assert!(!deck(&r).contains(&Card::Endings));
        let mut story = Story::new(r.period);
        r.totals.active_days = 1;
        story.fill(r);
        assert!(story.deck.is_empty(), "too little to be told");
    }
    #[test]
    fn steps_stay_inside_the_deck() {
        let mut story = Story::new(Period::Year(2026));
        story.fill(review());
        story.step(-1);
        assert_eq!(story.at, 0);
        story.go(5);
        story.step(1);
        assert_eq!(story.at, 5);
        story.step(-1);
        assert!(story.at == 4 && !story.ahead);
    }
    #[test]
    fn times_are_told_in_two_sizes() {
        let _turn = crate::speak("it");
        assert_eq!(clock(45 * 60), ("45".to_owned(), "minuti".to_owned()));
        assert_eq!(
            clock(3600 + 60),
            ("1".to_owned(), "ora e 1 minuto".to_owned())
        );
        assert_eq!(
            clock(214 * 3600 + 600),
            ("214".to_owned(), "ore".to_owned())
        );
        assert_eq!(
            file_name(Period::Month(2026, 3), Some(0)),
            "Sumiya 2026-03 01.png"
        );
    }
}
