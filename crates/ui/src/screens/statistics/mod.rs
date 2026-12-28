//! What reading looks like over time. Everything here comes from this computer and stays
//! on it.
mod goals;
mod period;
mod picker;
mod story;

use super::{Ctx, feed, library::trouble};
use crate::{
    Route, Ui,
    kit::{
        chart::{self, Chart, HeatDay, Mark, Part, Press, Scale},
        *,
    },
    overlay::{self, Item, Question},
    state::Screen,
};
use period::{Grain, Kind, Period, Point};
use rune::{Key, KeyEvent};
use std::rc::Rc;
use story::Story;
use sumiya_core::{CancellationToken, Day, Error, Event, MangaId, NoticeLevel};
use sumiya_i18n::{duration, language_name, number, t, t_args};
use sumiya_library::{Milestone, MilestoneKind, Share, Totals, Zone};
use sumiya_services::statistics::Dashboard;

const MAX: f32 = 1440.;
const GAP: f32 = 48.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Measure {
    Time,
    Pages,
    Chapters,
}
impl Measure {
    const ALL: [Self; 3] = [Self::Time, Self::Pages, Self::Chapters];
    fn key(self) -> &'static str {
        match self {
            Self::Time => "statistics-time-short",
            Self::Pages => "pages",
            Self::Chapters => "chapters",
        }
    }
    fn of(self, x: &Point) -> f64 {
        match self {
            Self::Time => x.seconds as f64,
            Self::Pages => x.pages as f64,
            Self::Chapters => f64::from(x.chapters),
        }
    }
    fn tell(self, value: f64) -> String {
        if self == Self::Time {
            duration(value as u64)
        } else {
            number(value)
        }
    }
}

pub struct StatisticsScreen {
    ctx: Ctx,
    period: Period,
    grain: Option<Grain>,
    measure: Measure,
    data: Option<Dashboard>,
    asked: CancellationToken,
    busy: bool,
    stale: bool,
    failed: Option<Error>,
    today: Day,
    place: Place,
    story: Option<Story>,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut StatisticsScreen, &mut Ui)) {
    ui.with::<StatisticsScreen, _>(f);
}

/// `1 h 20 min, 3 capitoli, 60 pagine`
fn told(seconds: u64, chapters: u32, pages: u64) -> String {
    if seconds == 0 {
        return t("statistics-nothing").into_owned();
    }
    let mut parts = vec![duration(seconds)];
    if chapters > 0 {
        parts.push(t_args(
            "chapters-count",
            &[("count", &chapters.to_string())],
        ));
    }
    if pages > 0 {
        parts.push(t_args("pages-count", &[("count", &pages.to_string())]));
    }
    parts.join(", ")
}
/// On a phone a whole chart opens the values that a pointer can inspect one by one.
enum Values {
    Course(Vec<Mark>),
    Days(Vec<HeatDay>),
    Hours,
}

struct Figures {
    title: &'static str,
    values: Rc<Values>,
}

impl Figures {
    fn show(title: &'static str, chart: El, values: Values) -> El {
        if !frame().mobile {
            return chart;
        }
        let values = Rc::new(values);
        let open = move |ui: &mut Ui, _: &mut Tx| {
            ui.overlays().show(Self {
                title,
                values: values.clone(),
            });
        };
        col()
            .w_full()
            .gap(4.)
            .child(chart.a11y_hidden().on_press(open.clone()))
            .child(
                button(format!("{title}-details"), t("details"))
                    .glyph(&icons::LIST)
                    .quiet()
                    .on(open)
                    .label(format!("{}: {}", t(title), t("details"))),
            )
    }

    fn line(&self, ui: &Ui, index: usize) -> El {
        let c = p();
        let (name, detail, day) = match &*self.values {
            Values::Course(marks) => {
                let mark = &marks[index];
                (mark.name.clone(), mark.detail.clone(), None)
            }
            Values::Days(days) => {
                let item = &days[days.len() - 1 - index];
                (item.name.clone(), item.detail.clone(), Some(item.day))
            }
            Values::Hours => {
                let Some(data) = ui
                    .screen::<StatisticsScreen>()
                    .and_then(|s| s.data.as_ref())
                else {
                    return el();
                };
                let (day, hour) = (index / 24, index % 24);
                let (name, detail) = chart::hour(day, hour, data.hours[day][hour]);
                (name, detail, None)
            }
        };
        let row = col()
            .w_full()
            .gap(3.)
            .py(8.)
            .role("listitem")
            .label(format!("{name}, {detail}"))
            .border_sides([0., 0., 1., 0.], c.line)
            .child(label(name, body(14., 580.), c.ink).w_full().wrap())
            .child(label(detail, body(12.5, 460.), c.ink2).w_full().wrap());
        if let Some(day) = day {
            row.role("button").focusable(true).press(c.press).on_press(
                move |ui: &mut Ui, tx: &mut Tx| {
                    ui.overlays().close_dialog();
                    screen(ui, |s, ui| {
                        s.place.forget();
                        s.set(ui, Period::custom(day, day));
                    });
                    tx.scroll_to_instant("statistics-scroll", 0., 0.);
                },
            )
        } else {
            row
        }
    }
}

impl overlay::Dialog for Figures {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let count = match &*self.values {
            Values::Course(marks) => marks.len(),
            Values::Days(days) => days.len(),
            Values::Hours => 7 * 24,
        };
        let list = rows(
            count,
            (68. * frame().text).max(56.),
            self.title,
            |_, i| format!("figure-{i}"),
            |ui, i| {
                ui.window()
                    .overlays
                    .dialog::<Self>()
                    .map_or_else(el, |d| d.line(ui, i))
            },
        );
        overlay::form("figures", t(self.title), list.role("list"), None)
    }
}

/// A heading, a hairline, and what stands under them.
fn block(title: &str, note: Option<String>, tail: Option<El>, width: f32, content: El) -> El {
    let c = p();
    let mut head = row()
        .w_full()
        .min_h((34. * frame().text).round())
        .gap(12.)
        .center_y()
        .child(
            label(t(title), display(18., 620.), c.ink)
                .role("heading")
                .level(2)
                .shrink()
                .wrap(),
        );
    if frame().mobile {
        head = head.flex_wrap();
    }
    if let Some(note) = note {
        head = head.child(label(note, body(12.5, 450.), c.ink3).wrap().shrink().mt(3.));
    }
    head = head.child(el().grow(1.).min_w(0.));
    head = if frame().mobile {
        col().w_full().gap(8.).child(head).children(tail)
    } else {
        head.children(tail)
    };
    col()
        .w(width)
        .gap(6.)
        .child(head)
        .child(rule())
        .child(el().w_full().pt(12.).child(content))
}
impl StatisticsScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let today = Zone::local().today();
        let mut s = Self {
            asked: ctx.scope.child_token(),
            ctx,
            period: Period::around(Kind::Month, today),
            grain: None,
            measure: Measure::Time,
            data: None,
            busy: false,
            stale: false,
            failed: None,
            today,
            place: Place::default(),
            story: None,
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.asked.cancel();
        self.asked = self.ctx.scope.child_token();
        self.busy = true;
        self.stale = false;
        self.today = Zone::local().today();
        let (app, page, range) = (ui.app.clone(), self.ctx.page, self.period.range(self.today));
        ui.work(
            &self.asked,
            async move { app.dashboard(range).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    s.busy = false;
                    match result {
                        Ok(data) => {
                            s.failed = None;
                            s.data = Some(data);
                        }
                        Err(e) => s.failed = Some(e),
                    }
                });
            },
        );
    }
    fn set(&mut self, ui: &mut Ui, period: Period) {
        if period != self.period {
            self.period = period;
            self.grain = None;
            self.load(ui);
        }
    }
    /// The days on show, without open ends.
    fn span(&self, data: &Dashboard) -> (Day, Day) {
        match self.period.kind {
            Kind::All => (data.first.unwrap_or(self.today), self.today),
            _ => (self.period.from, self.period.to),
        }
    }

    // ── Above everything ─────────────────────────────────────────────────────────────
    fn controls(&self, ui: &Ui) -> Vec<El> {
        let c = p();
        let kinds: Vec<_> = Kind::ALL.iter().map(|k| t(k.key())).collect();
        let current = Kind::ALL.iter().position(|k| *k == self.period.kind);
        let narrow = room() < 700.;
        let pick = |ui: &mut Ui, i: usize| match Kind::ALL[i] {
            Kind::Custom => picker::open(ui),
            kind => screen(ui, |s, ui| {
                // From one kind to another around the same days, as long as they are past.
                let day = if s.period.kind == Kind::All || s.period.holds(s.today) {
                    s.today
                } else {
                    s.period.to
                };
                s.set(ui, Period::around(kind, day));
            }),
        };
        let width = room() - 2. * gutter(MAX);
        let segment = if narrow { 86. } else { 112. };
        let needed = if frame().phone() {
            350.
        } else {
            segment * kinds.len() as f32 + 4.
        };
        let mut bar = vec![if frame().mobile && width < needed * frame().text {
            select(
                ui,
                "statistics-range",
                t("nav-statistics"),
                kinds,
                current,
                if frame().phone() {
                    width
                } else {
                    width.min(244.)
                },
                pick,
            )
        } else {
            segmented("statistics-range", &kinds, current, segment, pick)
        }];
        if self.period.kind != Kind::All {
            let first = self.data.as_ref().and_then(|d| d.first);
            let back = first.is_some_and(|f| f < self.period.from);
            let ahead = self.period.to < self.today;
            let turn = |key: &'static str, glyph, tip: &str, by: i32, on: bool| {
                tool(key, glyph, t(tip), move |ui, _| {
                    screen(ui, |s, ui| {
                        let to = s.period.step(by);
                        s.set(ui, to);
                    });
                })
                .disabled(!on)
                .opacity(if on { 1. } else { 0.35 })
            };
            bar.push(
                row()
                    .gap(2.)
                    .center_y()
                    .child(turn(
                        "statistics-previous",
                        &icons::PREV,
                        "previous",
                        -1,
                        back,
                    ))
                    .child(turn("statistics-next", &icons::NEXT, "next", 1, ahead)),
            );
            bar.push(
                label(self.period.title(), display(18., 600.), c.ink)
                    .shrink()
                    .wrap()
                    .live_region(rune::LiveRegion::Polite),
            );
        }
        bar
    }
    fn tools(&self, ui: &Ui) -> Vec<El> {
        let period = self.period.told(self.today);
        let name = match period {
            sumiya_services::statistics::Period::Year(y) => {
                t_args("year-title", &[("year", &y.to_string())])
            }
            sumiya_services::statistics::Period::Month(_, m) => {
                t_args("month-title", &[("month", &sumiya_i18n::month_name(m))])
            }
        };
        overlay::menu(
            ui,
            "statistics-more",
            Align::End,
            vec![
                Item::new("statistics-csv", t("statistics-export-csv"), |ui, tx| {
                    export(ui, tx, "csv")
                })
                .glyph(&icons::EXPORT),
                Item::new("statistics-json", t("statistics-export-json"), |ui, tx| {
                    export(ui, tx, "json")
                })
                .glyph(&icons::EXPORT),
                Item::rule(),
                Item::new("statistics-stop", t("statistics-collect"), |ui, _| {
                    ui.change(|s| s.privacy.statistics ^= true)
                })
                .checked(ui.settings().privacy.statistics),
                Item::new("statistics-clear", t("statistics-clear"), |ui, _| clear(ui))
                    .glyph(&icons::TRASH)
                    .danger(),
            ],
        );
        vec![
            if frame().mobile {
                tool("statistics-story", &icons::SPARK, name, move |ui, _| {
                    screen(ui, |s, ui| s.tell(ui, period))
                })
            } else {
                button("statistics-story", name)
                    .primary()
                    .glyph(&icons::SPARK)
                    .on(move |ui, _| screen(ui, |s, ui| s.tell(ui, period)))
            },
            tool("statistics-more", &icons::MORE, t("more"), |ui, _| {
                ui.overlays().toggle("statistics-more")
            })
            .has_popup(rune::HasPopup::Menu),
        ]
    }
    fn tell(&mut self, ui: &mut Ui, period: sumiya_services::statistics::Period) {
        self.story = Some(Story::new(period));
        let (app, page) = (ui.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.review(period).await },
            move |ui, result, _| match result {
                Ok(review) => {
                    ui.with_page::<Self, _>(page, |s, _| {
                        if let Some(story) = s.story.as_mut().filter(|x| x.period == period) {
                            story.fill(review);
                        }
                    });
                }
                Err(e) => {
                    ui.with_page::<Self, _>(page, |s, _| s.story = None);
                    ui.report(&e);
                }
            },
        );
    }

    // ── Blocks ───────────────────────────────────────────────────────────────────────
    /// The time in large figures, and the rest beside it.
    fn totals(&self, data: &Dashboard, width: f32) -> El {
        let c = p();
        let now = &data.stats.totals;
        let before = data.stats.before.as_ref();
        let compare = |of: fn(&Totals) -> f64| before.and_then(|b| period::change(of(now), of(b)));
        let days = data
            .range
            .from
            .zip(data.range.to)
            .map(|(a, b)| b.0 - a.0 + 1);
        let hero = {
            let mut under = row()
                .gap(8.)
                .center_y()
                .child(label(t("statistics-time"), body(13.5, 500.), c.ink2).nowrap());
            if let Some((change, days)) = compare(|x| x.seconds as f64).zip(days) {
                under = under.child(label(
                    t_args(
                        "statistics-compared-days",
                        &[("change", &change), ("count", &days.to_string())],
                    ),
                    body(13., 480.),
                    c.ink3,
                ));
            }
            let time = duration(now.seconds);
            let mut size: f32 = if width < 560. { 46. } else { 62. };
            if frame().mobile {
                let measured = rune::text::measure(&time, &[], figures(size, 640.), None).0;
                if measured > width {
                    size = (size * (width - 1.) / measured).floor();
                }
            }
            col()
                .gap(2.)
                .child(
                    label(time, figures(size, 640.), c.ink)
                        .key("statistics-total-time")
                        .w_full()
                        .wrap(),
                )
                .child(under.flex_wrap())
        };
        let active = f64::from(now.active_days.max(1));
        let per_page = if now.pages > 0 {
            now.seconds as f64 / now.pages as f64
        } else {
            0.
        };
        let facts: Vec<(String, &str, Option<String>)> = vec![
            (
                number(now.chapters.into()),
                "statistics-chapters",
                compare(|x| x.chapters.into()),
            ),
            (
                number(now.pages as f64),
                "statistics-pages",
                compare(|x| x.pages as f64),
            ),
            (
                number(now.volumes.into()),
                "statistics-volumes",
                compare(|x| x.volumes.into()),
            ),
            (
                number(now.titles.into()),
                "statistics-titles",
                compare(|x| x.titles.into()),
            ),
            (
                number(now.sittings.into()),
                "statistics-sessions",
                compare(|x| x.sittings.into()),
            ),
            (
                duration(now.average_sitting.into()),
                "statistics-session-average",
                compare(|x| x.average_sitting.into()),
            ),
            (
                duration((now.seconds as f64 / active) as u64),
                "statistics-active-average",
                None,
            ),
            (
                if per_page > 0. {
                    t_args("duration-seconds", &[("count", &number(per_page.round()))])
                } else {
                    "—".into()
                },
                "statistics-page-average",
                None,
            ),
        ];
        // Whole rows: a figure left alone on the last one looks forgotten.
        let cols = [8, 4]
            .into_iter()
            .find(|n| width / *n as f32 >= 140. * frame().text)
            .unwrap_or(2);
        let each = (width / cols as f32).floor();
        let mut grid = row().w_full().flex_wrap().gaps(20., 0.);
        for (i, (value, name, change)) in facts.into_iter().enumerate() {
            let first = i % cols == 0;
            let mut figure = row()
                .w_full()
                .gaps(3., 7.)
                .flex_wrap()
                .items_baseline()
                .child(label(value, figures(25., 620.), c.ink).shrink().wrap());
            if let Some(change) = change {
                figure = figure.child(
                    label(change, figures(13., 520.), c.ink3)
                        .nowrap()
                        .help(t("statistics-against-before")),
                );
            }
            grid = grid.child(
                col()
                    .w(each)
                    .pl(if first { 0. } else { 16. })
                    .pr(8.)
                    .gap(2.)
                    .border_sides([0., 0., 0., if first { 0. } else { 1. }], c.line)
                    .child(figure)
                    .child(
                        label(
                            t(name),
                            body(12.5, 450.).lh((16. * frame().text).round()),
                            c.ink3,
                        )
                        .w_full()
                        .wrap(),
                    ),
            );
        }
        col().w_full().gap(26.).child(hero).child(grid)
    }
    fn course(&self, data: &Dashboard, width: f32) -> El {
        let (from, to) = self.span(data);
        let options = period::grains(from, to);
        let grain = self
            .grain
            .filter(|g| options.contains(g))
            .unwrap_or_else(|| period::usual(from, to));
        let points = period::series(&data.stats.by_day, from, to, grain);
        let measure = self.measure;
        let most = points.iter().map(|x| measure.of(x)).fold(0., f64::max);
        let best = points
            .iter()
            .rposition(|x| most > 0. && measure.of(x) == most);
        let same_year = from.civil().0 == to.civil().0;
        let marks: Vec<Mark> = points
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let (year, month, day) = x.from.civil();
                let short = |m: u32| sumiya_i18n::month_short(m).into_owned();
                let label = match grain {
                    Grain::Day if self.period.kind == Kind::Week => {
                        sumiya_i18n::weekday_short(x.from.weekday()).into_owned()
                    }
                    Grain::Day if points.len() <= 45 => day.to_string(),
                    Grain::Day | Grain::Week => format!("{day} {}", short(month)),
                    Grain::Month if same_year => short(month),
                    Grain::Month => format!("{} {:02}", short(month), year % 100),
                    Grain::Year => year.to_string(),
                };
                let name = match grain {
                    Grain::Day => feed::capital(&sumiya_i18n::weekday_date(x.from)),
                    Grain::Week => feed::days(x.from, x.to),
                    Grain::Month => feed::capital(&sumiya_i18n::month_year(x.from)),
                    Grain::Year => year.to_string(),
                };
                Mark {
                    label,
                    name,
                    detail: told(x.seconds, x.chapters, x.pages),
                    value: measure.of(x),
                    spot: Some(i) == best,
                    caption: (Some(i) == best).then(|| measure.tell(most)),
                }
            })
            .collect();
        let height = if width < 560. { 170. } else { 220. };
        let scale = if measure == Measure::Time {
            Scale::time(most, 4)
        } else {
            Scale::new(most, 4)
        };
        let names: Vec<_> = Measure::ALL.iter().map(|m| t(m.key())).collect();
        let mut tail = if frame().mobile {
            col().w_full().gap(8.)
        } else {
            row().gaps(6., 8.).center_y().flex_wrap().justify_end()
        }
        .child(segmented(
            "statistics-measure",
            &names,
            Measure::ALL.iter().position(|m| *m == measure),
            78.,
            |ui, i| screen(ui, |s, _| s.measure = Measure::ALL[i]),
        ));
        if options.len() > 1 {
            let names: Vec<_> = options.iter().map(|g| t(g.key())).collect();
            let picks = options.clone();
            tail = tail.child(segmented(
                "statistics-grain",
                &names,
                options.iter().position(|g| *g == grain),
                78.,
                move |ui, i| {
                    let grain = picks[i];
                    screen(ui, |s, _| s.grain = Some(grain));
                },
            ));
        }
        let content = if most > 0. {
            chart::chart(&Chart {
                key: "statistics-course",
                title: format!("{}, {}", t("statistics-over-time"), t(measure.key())),
                marks: &marks,
                scale,
                tick: &|v| {
                    if v == 0. {
                        "0".to_owned()
                    } else {
                        measure.tell(v)
                    }
                },
                size: (width, height),
            })
        } else {
            quiet_note("statistics-none-here").h(height)
        };
        let content = Figures::show("statistics-over-time", content, Values::Course(marks));
        block("statistics-over-time", None, Some(tail), width, content)
    }
    fn calendar(&self, data: &Dashboard, width: f32) -> El {
        let c = p();
        let days: Vec<HeatDay> = data
            .year
            .iter()
            .map(|d| HeatDay {
                day: d.day,
                level: d.intensity,
                name: feed::capital(&sumiya_i18n::weekday_date(d.day)),
                detail: told(d.seconds, d.chapters, d.pages.into()),
            })
            .collect();
        let read = data.year.iter().filter(|d| d.seconds > 0).count();
        let streak = &data.stats.streaks;
        let calendar = chart::heat(
            "statistics-calendar",
            t("statistics-calendar").into_owned(),
            &days,
            self.today,
            width,
            |ui, day| {
                screen(ui, |s, ui| s.set(ui, Period::custom(day, day)));
            },
        );
        let calendar = Figures::show("statistics-calendar", calendar, Values::Days(days));
        let run = |value: u32, name: &str, detail: Option<String>, glyph: Option<&'static Icon>| {
            let mut figure = row().gap(7.).center_y();
            if let Some(glyph) = glyph {
                figure = figure.child(icon(glyph, 19.).color(c.accent_ink));
            }
            let mut words = col().max_w(width).gap(1.).child(
                figure.child(
                    label(
                        t_args("days-count", &[("count", &value.to_string())]),
                        figures(20., 620.),
                        c.ink,
                    )
                    .nowrap(),
                ),
            );
            words = words.child(label(t(name), body(12.5, 450.), c.ink3).wrap());
            words.children(detail.map(|d| label(d, body(12., 450.), c.ink3).wrap()))
        };
        let longest = streak
            .longest_from
            .zip(streak.longest_to)
            .map(|(a, b)| feed::days(a, b));
        let facts = row()
            .gaps(14., 36.)
            .flex_wrap()
            .items_start()
            .child(run(
                streak.current,
                "statistics-streak",
                None,
                (streak.current > 0).then_some(&icons::FLAME),
            ))
            .child(run(streak.longest, "statistics-streak-best", longest, None));
        block(
            "statistics-calendar",
            Some(t_args(
                "statistics-days-read",
                &[("count", &read.to_string())],
            )),
            Some(chart::heat_legend(
                t("statistics-less"),
                t("statistics-more-read"),
            )),
            width,
            col().w_full().gap(20.).child(calendar).child(facts),
        )
    }
    fn hours(&self, data: &Dashboard, width: f32) -> El {
        let by_hour = &data.stats.by_hour;
        let best = (0..24)
            .rev()
            .max_by_key(|h| by_hour[*h])
            .filter(|h| by_hour[*h] > 0);
        let note = best.map(|h| {
            t_args(
                "statistics-best-hour",
                &[("from", &h.to_string()), ("to", &(h + 1).to_string())],
            )
        });
        block(
            "statistics-by-hour",
            note,
            None,
            width,
            Figures::show(
                "statistics-by-hour",
                chart::hours(
                    "statistics-hours",
                    t("statistics-by-hour").into_owned(),
                    &data.hours,
                    width,
                ),
                Values::Hours,
            ),
        )
    }
    fn titles(&self, ui: &Ui, data: &Dashboard, width: f32) -> El {
        let list: Vec<Part> = data
            .stats
            .titles
            .iter()
            .take(8)
            .enumerate()
            .map(|(i, x)| {
                let tall = (46. * frame().text).round();
                let wide = (tall * 0.7).round();
                let art = x
                    .manga
                    .and_then(|id| ui.covers.get(id, x.cover_revision, wide));
                Part {
                    key: format!("top-title-{i}"),
                    name: x.title.clone(),
                    value: duration(x.seconds),
                    detail: t_args("chapters-count", &[("count", &x.chapters.to_string())]),
                    amount: x.seconds as f64,
                    lead: Some(cover(art, &x.title, wide, tall)),
                    press: x.manga.map(|id| -> Press {
                        Box::new(move |ui, tx| feed::open(ui, tx, Route::Manga(id)))
                    }),
                }
            })
            .collect();
        block(
            "statistics-by-title",
            None,
            None,
            width,
            listed("top-titles", "statistics-by-title", list),
        )
    }
    fn shares(
        &self,
        key: &'static str,
        title: &'static str,
        list: &[Share],
        width: f32,
        name: fn(&Share) -> String,
    ) -> El {
        let list: Vec<Part> = list
            .iter()
            .take(8)
            .enumerate()
            .map(|(i, x)| Part {
                key: format!("{key}-{i}"),
                name: name(x),
                value: duration(x.seconds),
                detail: t_args("titles-count", &[("count", &x.titles.to_string())]),
                amount: x.seconds as f64,
                lead: None,
                press: None,
            })
            .collect();
        block(title, None, None, width, listed(key, title, list))
    }
    fn completion(&self, data: &Dashboard, width: f32) -> El {
        let c = p();
        let done = &data.stats.completion;
        let part = f64::from(done.read) / f64::from(done.chapters.max(1));
        let begun = done.titles.saturating_sub(done.finished + done.untouched);
        let pieces = [
            (
                t("statistics-finished").into_owned(),
                u64::from(done.finished),
                4,
            ),
            (t("statistics-begun").into_owned(), u64::from(begun), 2),
            (
                t("statistics-untouched").into_owned(),
                u64::from(done.untouched),
                0,
            ),
        ];
        let words = t_args(
            "statistics-completion-chapters",
            &[
                ("read", &number(done.read.into())),
                ("total", &number(done.chapters.into())),
                ("part", &sumiya_i18n::percent(part)),
            ],
        );
        block(
            "statistics-completion",
            None,
            None,
            width,
            col()
                .w_full()
                .gap(14.)
                .child(chart::whole(
                    "completion",
                    t("statistics-completion").into_owned(),
                    &pieces,
                    width,
                ))
                .child(label(words, body(12.5, 450.), c.ink3).w_full().wrap()),
        )
    }
    fn milestones(&self, data: &Dashboard, width: f32) -> El {
        let c = p();
        let mut reached: Vec<&Milestone> = data
            .milestones
            .iter()
            .filter(|m| m.reached.is_some())
            .collect();
        reached.sort_by_key(|m| std::cmp::Reverse((m.reached, m.value)));
        let mut list = col().role("list").w_full();
        for m in data
            .milestones
            .iter()
            .filter(|m| m.reached.is_none() && m.current > 0)
        {
            let part = m.current as f32 / m.value.max(1) as f32;
            list = list.child(
                col()
                    .role("listitem")
                    .w_full()
                    .py(7.)
                    .gap(6.)
                    .child(
                        row()
                            .w_full()
                            .gap(8.)
                            .items_baseline()
                            .child(
                                label(milestone(m), body(13., 560.), c.ink)
                                    .truncate()
                                    .shrink(),
                            )
                            .child(el().grow(1.))
                            .child(
                                label(
                                    t_args(
                                        "of-total",
                                        &[
                                            ("done", &number(m.current.into())),
                                            ("total", &number(m.value.into())),
                                        ],
                                    ),
                                    figures(13.5, 480.),
                                    c.ink3,
                                )
                                .nowrap(),
                            ),
                    )
                    .child(meter_with(part, 3., c.ink3)),
            );
        }
        let mut past = col().role("list").w_full().pt(8.);
        for m in reached.into_iter().take(6) {
            let when = m.reached.map(sumiya_i18n::day).unwrap_or_default();
            past = past.child(
                row()
                    .role("listitem")
                    .w_full()
                    .h((32. * frame().text).round())
                    .gap(10.)
                    .center_y()
                    .child(icon(&icons::TROPHY, 16.).color(c.ink3))
                    .child(
                        label(milestone(m), body(13., 540.), c.ink)
                            .truncate()
                            .shrink(),
                    )
                    .child(el().grow(1.))
                    .child(label(when, body(12.5, 450.), c.ink3).nowrap()),
            );
        }
        block(
            "statistics-milestones",
            None,
            None,
            width,
            col().w_full().child(list).child(past),
        )
    }
    fn latest(&self, data: &Dashboard, width: f32) -> El {
        let c = p();
        let mut list = col().role("list").w_full();
        for (i, x) in data.sittings.iter().take(8).enumerate() {
            let day = Zone::local().day(x.started);
            let mut detail = format!(
                "{}, {}",
                feed::day_name(day, self.today),
                sumiya_i18n::time(x.started)
            );
            if x.others > 0 {
                detail = format!(
                    "{detail} · {}",
                    t_args("statistics-and-others", &[("count", &x.others.to_string())])
                );
            }
            list = list.child(small_line(
                format!("sitting-{i}"),
                x.manga,
                &x.title,
                detail,
                duration(x.seconds),
            ));
        }
        if data.sittings.is_empty() {
            return block(
                "statistics-latest",
                None,
                None,
                width,
                quiet_note("statistics-none-here"),
            );
        }
        let mut content = col().w_full().child(list);
        if !data.binges.is_empty() {
            content = content.child(
                label(t("statistics-binges"), display(15., 600.), c.ink)
                    .pt(16.)
                    .pb(4.)
                    .role("heading")
                    .level(3),
            );
            for (i, b) in data.binges.iter().take(3).enumerate() {
                let detail = format!(
                    "{} · {}",
                    sumiya_i18n::day(b.day),
                    duration(b.title.seconds)
                );
                let value = t_args(
                    "chapters-count",
                    &[("count", &b.title.chapters.to_string())],
                );
                content = content.child(small_line(
                    format!("binge-{i}"),
                    b.title.manga,
                    &b.title.title,
                    detail,
                    value,
                ));
            }
        }
        block("statistics-latest", None, None, width, content)
    }

    fn body(&self, ui: &Ui, width: f32, data: &Dashboard) -> El {
        let mut page = col().key("dashboard").w_full().gap(40.);
        page = page
            .child(self.totals(data, width))
            .child(self.course(data, width))
            .child(self.calendar(data, width));
        let two = columns_of(width, 480., 2);
        let list: Vec<Recipe<'_>> = vec![
            Box::new(|w| self.hours(data, w)),
            Box::new(|w| goals::block(&data.goals, w)),
            Box::new(|w| self.titles(ui, data, w)),
            Box::new(|w| self.latest(data, w)),
        ];
        page = page.child(flow(width, two, list));
        let stats = &data.stats;
        let four = columns_of(width, 270., 3);
        let mut small: Vec<Recipe<'_>> = vec![Box::new(|w| {
            self.shares("top-genres", "statistics-by-genre", &stats.genres, w, |x| {
                x.label.clone()
            })
        })];
        if !stats.authors.is_empty() {
            small.push(Box::new(|w| {
                self.shares(
                    "top-authors",
                    "statistics-by-author",
                    &stats.authors,
                    w,
                    |x| x.label.clone(),
                )
            }));
        }
        if !stats.artists.is_empty() {
            small.push(Box::new(|w| {
                self.shares(
                    "top-artists",
                    "statistics-by-artist",
                    &stats.artists,
                    w,
                    |x| x.label.clone(),
                )
            }));
        }
        small.push(Box::new(|w| {
            self.shares(
                "top-sources",
                "statistics-by-source",
                &stats.sources,
                w,
                source,
            )
        }));
        small.push(Box::new(|w| {
            self.shares(
                "top-languages",
                "statistics-by-language",
                &stats.languages,
                w,
                language,
            )
        }));
        page = page.child(flow(width, four, small));
        let last: Vec<Recipe<'_>> = vec![
            Box::new(|w| self.milestones(data, w)),
            Box::new(|w| self.completion(data, w)),
        ];
        page.child(flow(width, two, last)).child(
            row()
                .w_full()
                .pt(6.)
                .gap(9.)
                .center_y()
                .child(icon(&icons::SHIELD, 15.).color(p().ink3))
                .child(
                    label(t("statistics-local"), body(12.5, 450.), p().ink3)
                        .shrink()
                        .wrap(),
                ),
        )
    }
}

/// A block, built once its width is known.
type Recipe<'a> = Box<dyn Fn(f32) -> El + 'a>;
fn columns_of(width: f32, least: f32, most: usize) -> usize {
    (((width + GAP) / (least * frame().text.min(1.25) + GAP)).floor() as usize).clamp(1, most)
}
/// Blocks beside each other, line after line.
fn flow(width: f32, cols: usize, list: Vec<Recipe<'_>>) -> El {
    let each = ((width - GAP * (cols as f32 - 1.)) / cols as f32).floor();
    let mut lines = col().w_full().gap(40.);
    let mut line = row().w_full().gap(GAP).items_start();
    let mut n = 0;
    for make in list {
        line = line.child(make(each));
        n += 1;
        if n == cols {
            lines = lines.child(line);
            line = row().w_full().gap(GAP).items_start();
            n = 0;
        }
    }
    if n > 0 { lines.child(line) } else { lines }
}
fn listed(key: &str, title: &str, list: Vec<Part>) -> El {
    if list.is_empty() {
        quiet_note("statistics-none-here")
    } else {
        chart::parts(key, t(title).into_owned(), list)
    }
}
fn quiet_note(key: &str) -> El {
    row()
        .w_full()
        .min_h(60.)
        .center_y()
        .child(label(t(key), body(13., 450.), p().ink3).w_full().wrap())
}
fn small_line(key: String, id: Option<MangaId>, title: &str, detail: String, value: String) -> El {
    let c = p();
    let mut line = row()
        .key(key)
        .role("listitem")
        .label(format!("{title}, {detail}, {value}"))
        .w_full()
        .min_h((44. * frame().text).round().max(touch(0., 48.)))
        .gap(12.)
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .gap(2.)
                .child(label(title.to_owned(), body(13., 560.), c.ink).truncate())
                .child(label(detail, body(12., 450.), c.ink3).truncate()),
        )
        .child(label(value, figures(14., 540.), c.ink2).nowrap());
    if let Some(id) = id {
        line = line
            .role("link")
            .focusable(true)
            .hover(c.hover)
            .cursor(Cursor::Pointer)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| feed::open(ui, tx, Route::Manga(id)));
    }
    line
}
fn source(x: &Share) -> String {
    if x.key.is_empty() {
        t("sources-local-short").into_owned()
    } else if x.label.is_empty() {
        t("unknown").into_owned()
    } else {
        x.label.clone()
    }
}
fn language(x: &Share) -> String {
    if x.key.is_empty() {
        t("unknown").into_owned()
    } else {
        feed::capital(&language_name(&x.key))
    }
}
fn milestone(m: &Milestone) -> String {
    let key = match m.kind {
        MilestoneKind::Hours => "milestone-hours",
        MilestoneKind::Pages => "milestone-pages",
        MilestoneKind::Chapters => "milestone-chapters",
        MilestoneKind::Titles => "milestone-titles",
        MilestoneKind::Streak => "milestone-streak",
    };
    t_args(key, &[("count", &m.value.to_string())])
}

fn export(ui: &mut Ui, tx: &mut Tx, kind: &'static str) {
    let today = Zone::local().today().civil();
    let name = format!("Sumiya {:04}-{:02}-{:02}.{kind}", today.0, today.1, today.2);
    let options = rune::FileDialogOptions {
        file_name: Some(name),
        ..crate::files::options("statistics-export")
    };
    let options = options.filter(kind.to_uppercase(), &[kind]);
    crate::system::ask_save(ui, tx, options, move |ui, path, _| {
        let app = ui.app.clone();
        let shown = path.clone();
        ui.act(
            async move { app.export_statistics(path).await },
            move |ui, (), _| saved(ui, shown),
        );
    });
}
/// A file was written: say where, and offer to show it.
fn saved(ui: &mut Ui, path: std::path::PathBuf) {
    crate::system::saved(ui, path, |ui, path| {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = t_args("notice-exported", &[("path", &name)]);
        crate::system::written(ui, text, path);
    });
}
/// Everything measured so far goes away.
pub fn clear(ui: &mut Ui) {
    ui.confirm(
        Question::new(
            t("dialog-clear-statistics"),
            t("dialog-clear-statistics-body"),
            t("clear"),
            |ui, _| {
                let app = ui.app.clone();
                ui.act(
                    async move { app.query(|library| library.clear_statistics(None)).await },
                    |ui, (), _| {
                        ui.overlays()
                            .toast(NoticeLevel::Success, t("statistics-cleared"));
                    },
                );
            },
        )
        .danger(),
    );
}

impl Screen for StatisticsScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-statistics").into_owned()
    }
    fn view(&self, ui: &Ui, cx: &mut Cx<Ui>) -> El {
        if let Some(story) = &self.story {
            return story.view(ui, cx);
        }
        let g = gutter(MAX);
        let width = (room() - 2. * g).floor();
        let on = ui.settings().privacy.statistics;
        let mut sheet = Sheet::new(self.title(ui), el()).max(MAX);
        let nothing = self.data.as_ref().is_some_and(|d| d.first.is_none());
        if self.data.is_some() && !nothing {
            sheet = sheet
                .busy(self.busy)
                .tools(self.tools(ui))
                .bar(self.controls(ui));
        }
        let off = || {
            note(
                "statistics-off",
                &icons::STATISTICS,
                t("statistics-off"),
                Some(
                    button("statistics-on", t("statistics-turn-on"))
                        .primary()
                        .on(|ui, _| ui.change(|s| s.privacy.statistics = true)),
                ),
            )
        };
        sheet.body = if let Some(e) = &self.failed {
            trouble(e, g, |ui, _| screen(ui, |s, ui| s.load(ui)))
        } else if let Some(data) = &self.data {
            if nothing {
                let actions = if on {
                    vec![
                        button("go-library", t("command-library"))
                            .primary()
                            .glyph(&icons::LIBRARY)
                            .on(|ui, _| ui.start(Route::Library)),
                    ]
                } else {
                    vec![
                        button("statistics-on", t("statistics-turn-on"))
                            .primary()
                            .on(|ui, _| ui.change(|s| s.privacy.statistics = true)),
                    ]
                };
                let (title, hint) = if on {
                    ("empty-statistics", "empty-statistics-more")
                } else {
                    ("statistics-off", "statistics-off-more")
                };
                col()
                    .w_full()
                    .grow(1.)
                    .px(g)
                    .child(empty(t(title), t(hint), actions, false))
            } else {
                let mut page = col().w_full().px(g).pt(6.).pb(64.).gap(24.);
                if !on {
                    page = page.child(off());
                }
                scroller_at(
                    "statistics-scroll",
                    &self.place,
                    page.child(self.body(ui, width, data)),
                )
            }
        } else {
            col().w_full().px(g).child(skeleton())
        };
        sheet.build()
    }
    fn immersive(&self) -> bool {
        self.story.is_some()
    }
    fn bar_scheme(&self) -> Option<rune::ColorScheme> {
        self.story.as_ref()?.bar_scheme()
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            // Goals have their own key but share the settings event.
            Event::Library | Event::Settings => self.stale = true,
            Event::Manga(_) if ui.page().key != self.ctx.page => self.stale = true,
            _ => {}
        }
    }
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        if let Some(story) = &mut self.story {
            return story.tick(ui, tx);
        }
        if self.stale && !self.busy {
            self.load(ui);
            return true;
        }
        false
    }
    fn hidden(&mut self, _: &mut Ui) {
        self.story = None;
    }
    fn takes_back(&self) -> bool {
        self.story.is_some()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if let Some(story) = &mut self.story {
            match story.key(e) {
                story::Used::Yes => return true,
                story::Used::Close => {
                    self.story = None;
                    return true;
                }
                story::Used::No => return false,
            }
        }
        if e.mods.cmd || e.mods.alt || tx.text_focused() || self.period.kind == Kind::All {
            return false;
        }
        let by = match e.key {
            Key::PageUp => -1,
            Key::PageDown => 1,
            _ => return false,
        };
        let to = self.period.step(by);
        if by < 0 || to.from <= self.today {
            self.set(ui, to);
        }
        true
    }
}
