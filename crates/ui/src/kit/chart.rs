//! Charts. The marks are made of ordinary elements: each has a name that a tooltip shows
//! under the pointer and under the keyboard, and that a screen reader says. One ink for
//! everything measured, the spot colour only for the mark that matters.
use super::*;
use rune::{FocusGroupAxis, LineCap, Shape};
use sumiya_core::Day;

/// A whole number of device pixels, so that thin marks stay sharp.
fn crisp(v: f32) -> f32 {
    let scale = frame().scale.max(1.);
    (v * scale).round() / scale
}

/// An axis from zero to a round number, in round steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub step: f64,
    pub steps: usize,
}
impl Scale {
    /// `wanted` is about how many steps there is room for.
    pub fn new(max: f64, wanted: usize) -> Self {
        let rough = max.max(1.) / wanted.max(1) as f64;
        let power = 10f64.powf(rough.log10().floor());
        let step = [1., 2., 5., 10.]
            .into_iter()
            .map(|n| n * power)
            .find(|s| *s >= rough * 0.999)
            .unwrap_or(rough);
        Self::fit(max, step.max(1.))
    }
    /// Seconds, in steps people count time with.
    pub fn time(max: f64, wanted: usize) -> Self {
        const MINUTE: f64 = 60.;
        const HOUR: f64 = 3600.;
        const DAY: f64 = 86_400.;
        let rough = max.max(MINUTE) / wanted.max(1) as f64;
        let steps = [
            MINUTE,
            2. * MINUTE,
            5. * MINUTE,
            10. * MINUTE,
            15. * MINUTE,
            30. * MINUTE,
            HOUR,
            2. * HOUR,
            3. * HOUR,
            6. * HOUR,
            12. * HOUR,
            DAY,
            2. * DAY,
            5. * DAY,
            10. * DAY,
            20. * DAY,
            50. * DAY,
        ];
        let step = steps
            .into_iter()
            .find(|s| *s >= rough * 0.999)
            .unwrap_or((rough / DAY).ceil() * DAY);
        Self::fit(max, step)
    }
    fn fit(max: f64, step: f64) -> Self {
        Self {
            step,
            steps: ((max / step - 1e-6).ceil() as usize).max(1),
        }
    }
    pub fn top(&self) -> f64 {
        self.step * self.steps as f64
    }
    pub fn fraction(&self, value: f64) -> f32 {
        (value / self.top()).clamp(0., 1.) as f32
    }
    pub fn ticks(&self) -> impl Iterator<Item = f64> {
        let step = self.step;
        (0..=self.steps).map(move |n| step * n as f64)
    }
}

/// How many levels of intensity marks have, from almost nothing to the most.
pub const LEVELS: u8 = 4;
/// The ink of a mark by its level; zero is the empty place.
pub fn level_ink(level: u8) -> Color {
    let c = p();
    match level {
        0 => mix(c.bg, c.raised, 0.7),
        1 => mix(c.raised, c.ink2, 0.28),
        2 => mix(c.raised, c.ink2, 0.52),
        3 => mix(c.raised, c.ink2, 0.76),
        _ => c.ink2,
    }
}
/// A quarter of the values above zero for each level.
pub fn levels(values: &[u64]) -> Vec<u8> {
    let mut some: Vec<u64> = values.iter().copied().filter(|v| *v > 0).collect();
    some.sort_unstable();
    values
        .iter()
        .map(|v| {
            if *v == 0 {
                return 0;
            }
            let below = some.partition_point(|s| s < v);
            1 + (below * usize::from(LEVELS) / some.len()).min(usize::from(LEVELS) - 1) as u8
        })
        .collect()
}
/// A square of a calendar or of a grid. With a contrast theme its size says the level
/// too, like the dots of a printed screen.
fn patch(level: u8, size: (f32, f32)) -> El {
    let c = p();
    let radius = if size.0.min(size.1) < 9. { 1. } else { 2. };
    let face = el().size(size.0, size.1).radius(radius);
    if !c.contrast {
        return face.fill(level_ink(level));
    }
    let part = f32::from(level) / f32::from(LEVELS);
    let dot = (level > 0).then(|| {
        el().size(crisp(size.0 * part), crisp(size.1 * part))
            .fill(c.ink)
    });
    face.border(1., c.line).center().children(dot)
}
/// The square to look at, in the spot colour.
fn spot(size: (f32, f32)) -> El {
    el().size(size.0, size.1).radius(2.).fill(p().accent)
}
/// The square of today. A gap keeps the ring apart from the lightest inks.
fn ringed(level: u8, size: (f32, f32)) -> El {
    let c = p();
    let edge = 1.5 + 1.;
    let inner = (size.0 - 2. * edge, size.1 - 2. * edge);
    el().size(size.0, size.1)
        .radius(2.)
        .fill(c.bg)
        .border(1.5, c.accent_ink)
        .center()
        .child(patch(level, inner))
}

/// One measured thing along an axis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mark {
    /// Under the axis. Not every one is shown when there is no room.
    pub label: String,
    /// The first line of the tooltip and the name for screen readers.
    pub name: String,
    pub detail: String,
    pub value: f64,
    /// The one to look at: the most, or today.
    pub spot: bool,
    /// Written over the mark.
    pub caption: Option<String>,
}
impl Mark {
    fn spoken(&self) -> String {
        if self.detail.is_empty() {
            self.name.clone()
        } else {
            format!("{}, {}", self.name, self.detail)
        }
    }
}
pub struct Chart<'a> {
    pub key: &'a str,
    /// What is measured, for screen readers.
    pub title: String,
    pub marks: &'a [Mark],
    pub scale: Scale,
    /// Writes a value of the axis.
    pub tick: &'a dyn Fn(f64) -> String,
    pub size: (f32, f32),
}

/// Which labels to show so that none touches the next: every `n`-th.
pub fn thin(count: usize, band: f32, widest: f32) -> usize {
    if count == 0 || band <= 0. {
        return 1;
    }
    let every = (widest / band).ceil().max(1.) as usize;
    // Steps people expect when there are many.
    [1, 2, 3, 5, 7, 10, 14, 20, 30, 50, 100]
        .into_iter()
        .find(|n| *n >= every)
        .unwrap_or(every)
}
/// About how wide a short text is in the figures of an axis.
fn breadth(text: &str) -> f32 {
    text.chars().count() as f32 * 6.4 * frame().text
}

const FOOT: f32 = 22.;
/// Values over time or over a few names. Columns while there is room for them, a line
/// over a tint when there are too many.
pub fn chart(chart: &Chart<'_>) -> El {
    let c = p();
    let (width, height) = chart.size;
    let text = frame().text;
    let foot = (FOOT * text).round();
    let ticks: Vec<(f64, String)> = chart.scale.ticks().map(|v| (v, (chart.tick)(v))).collect();
    let gutter = ticks
        .iter()
        .map(|(_, t)| breadth(t))
        .fold(16., f32::max)
        .ceil()
        + 10.;
    let plot = ((width - gutter).max(40.), (height - foot).max(40.));
    let count = chart.marks.len().max(1);
    let band = plot.0 / count as f32;
    let at = |value: f64| crisp(plot.1 * (1. - chart.scale.fraction(value)));

    let mut root = el()
        .key(chart.key.to_owned())
        .role("figure")
        .label(chart.title.clone())
        .size(
            width,
            height
                + if chart.marks.iter().any(|m| m.caption.is_some()) {
                    14.
                } else {
                    0.
                },
        )
        .pt(if chart.marks.iter().any(|m| m.caption.is_some()) {
            14.
        } else {
            0.
        });
    let mut face = el().size(width, height);
    for (value, title) in &ticks {
        let y = at(*value);
        let zero = *value == 0.;
        face = face
            .child(
                el().absolute(gutter, y)
                    .size(plot.0, crisp(1.))
                    .fill(if zero { c.line_strong } else { c.line })
                    .a11y_hidden(),
            )
            .child(
                row()
                    .absolute(0., y - 8.)
                    .size(gutter - 10., 16.)
                    .center_y()
                    .justify_end()
                    .a11y_hidden()
                    .child(label(title.clone(), figures(11.5, 450.), c.ink3).nowrap()),
            );
    }
    let line = band < 7.;
    if line && chart.marks.len() > 1 {
        face = face.child(curve(chart, plot, band).absolute(gutter, 0.).a11y_hidden());
    }
    let mut bands = row()
        .key("bands")
        .absolute(gutter, 0.)
        .size(plot.0, plot.1)
        .focus_group()
        .focus_group_axis(FocusGroupAxis::Horizontal)
        .focus_group_wrap(false);
    let thick = (band * 0.66).clamp(2., 34.);
    for (i, mark) in chart.marks.iter().enumerate() {
        let (left, right) = (crisp(band * i as f32), crisp(band * (i + 1) as f32));
        let mut slot = el().size(right - left, plot.1);
        if !frame().mobile {
            slot = slot
                .key(format!("mark-{i}"))
                .role("img")
                .label(mark.spoken())
                .help(mark.name.clone())
                .help_above()
                .focusable(true)
                .hover_group();
            if !mark.detail.is_empty() {
                slot = slot.help_row(mark.detail.clone());
            }
        }
        let top = at(mark.value);
        let tall = plot.1 - top;
        if line {
            slot = slot.child(
                el().absolute((right - left) / 2. - 0.5, 0.)
                    .size(1., plot.1)
                    .group_fill(c.ink3)
                    .a11y_hidden(),
            );
            if mark.spot || mark.value > 0. {
                let side = 7.;
                slot = slot.child(
                    el().absolute((right - left - side) / 2., top - side / 2.)
                        .size(side, side)
                        .radius(side / 2.)
                        .fill(if mark.spot {
                            c.accent
                        } else {
                            Color::TRANSPARENT
                        })
                        .group_fill(if mark.spot { c.accent } else { c.ink })
                        .a11y_hidden(),
                );
            }
        } else {
            let thick = crisp(thick);
            // Something read is never drawn as nothing.
            let tall = if mark.value > 0. { tall.max(2.) } else { 0. };
            slot = slot.child(
                el().key("bar")
                    .absolute(crisp((right - left - thick) / 2.), plot.1 - tall)
                    .size(thick, tall)
                    .corners([2., 2., 0., 0.])
                    .fill(if mark.spot { c.accent } else { c.ink3 })
                    .group_fill(if mark.spot { c.accent } else { c.ink2 })
                    .border(if mark.spot && !c.dark { 1. } else { 0. }, c.accent_ink)
                    .motion(rune::tok::motion::SNAP)
                    .a11y_hidden(),
            );
        }
        if let Some(caption) = &mark.caption {
            let wide = breadth(caption) + 12.;
            let middle = (right - left) / 2.;
            // Kept inside the chart at both ends.
            let from = (left + middle - wide / 2.).clamp(0., (plot.0 - wide).max(0.)) - left;
            slot = slot.child(
                row()
                    .absolute(from, top - 19.)
                    .size(wide, 16.)
                    .center()
                    .inert()
                    .a11y_hidden()
                    .child(label(caption.clone(), figures(12.5, 650.), c.ink).nowrap()),
            );
        }
        bands = bands.child(slot);
    }
    face = face.child(bands);
    let widest = chart
        .marks
        .iter()
        .map(|m| breadth(&m.label))
        .fold(0., f32::max)
        + 10.;
    let every = thin(chart.marks.len(), band, widest);
    for (i, mark) in chart
        .marks
        .iter()
        .enumerate()
        .filter(|(i, m)| i % every == 0 && !m.label.is_empty())
    {
        let wide = breadth(&mark.label) + 8.;
        let x = (gutter + band * (i as f32 + 0.5) - wide / 2.).min(width - wide);
        face = face.child(
            row()
                .absolute(x, plot.1 + 5.)
                .size(wide, foot - 5.)
                .justify_center()
                .a11y_hidden()
                .child(
                    label(
                        mark.label.clone(),
                        figures(12., if mark.spot { 600. } else { 450. }),
                        if mark.spot { c.ink } else { c.ink3 },
                    )
                    .nowrap(),
                ),
        );
    }
    root = root.child(face);
    root
}
fn curve(chart: &Chart<'_>, plot: (f32, f32), band: f32) -> El {
    let c = p();
    let points: Vec<[f32; 2]> = chart
        .marks
        .iter()
        .enumerate()
        .map(|(i, m)| {
            [
                band * (i as f32 + 0.5),
                plot.1 * (1. - chart.scale.fraction(m.value)),
            ]
        })
        .collect();
    let mut under = points.clone();
    under.push([band * (points.len() as f32 - 0.5), plot.1]);
    under.push([band * 0.5, plot.1]);
    let shape = Shape::new()
        .fill(under, c.ink3.alpha(if c.contrast { 0. } else { 0.20 }))
        .stroke(points, 1.5, c.ink3);
    el().size(plot.0, plot.1).shape(shape)
}

/// Days in columns of seven, Monday first.
pub struct HeatDay {
    pub day: Day,
    pub level: u8,
    pub name: String,
    pub detail: String,
}
/// Months told along the top of a calendar: the week where each begins, and its number.
/// A month that would touch the one before it is left out.
pub fn month_marks(days: &[Day], least: usize) -> Vec<(usize, u32)> {
    let mut out: Vec<(usize, u32)> = Vec::new();
    for (week, first) in days.iter().step_by(7).enumerate() {
        let (_, month, _) = first.civil();
        let new = week == 0 || days[(week - 1) * 7].civil().1 != month;
        if !new {
            continue;
        }
        if let Some((last, _)) = out.last()
            && week - last < least
        {
            // The first month may be only a few days long: the next one says more.
            out.pop();
        }
        out.push((week, month));
    }
    out
}
/// How large the squares of a calendar may be, and how many weeks fit.
pub fn heat_shape(width: f32, weeks: usize) -> (f32, f32, usize) {
    const GAP: f32 = 3.;
    let gutter = heat_gutter();
    let cell = ((width - gutter + GAP) / weeks.max(1) as f32 - GAP)
        .floor()
        .min(24.);
    if cell >= 9. {
        return (cell, GAP, weeks);
    }
    let cell = 10.;
    (
        cell,
        GAP,
        (((width - gutter + GAP) / (cell + GAP)).floor() as usize).clamp(1, weeks.max(1)),
    )
}
fn heat_gutter() -> f32 {
    (30. * frame().text).round()
}
/// The calendar of a year. `days` begins on a Monday; the latest weeks win when not all
/// of them fit. Pressing a day calls `press`.
pub fn heat(
    key: &str,
    title: String,
    days: &[HeatDay],
    today: Day,
    width: f32,
    press: impl Fn(&mut crate::Ui, Day) + Clone + 'static,
) -> El {
    let c = p();
    let (cell, gap, weeks) = heat_shape(width, days.len().div_ceil(7));
    let days = &days[(days.len().div_ceil(7) - weeks) * 7..];
    let step = cell + gap;
    let gutter = heat_gutter();
    let head = (18. * frame().text).round();
    let mut face = el()
        .key(key.to_owned())
        .role("figure")
        .label(title)
        .size(gutter + step * weeks as f32 - gap, head + step * 7. - gap);
    let least = ((34. * frame().text) / step).ceil() as usize;
    let all: Vec<Day> = days.iter().map(|d| d.day).collect();
    for (week, month) in month_marks(&all, least) {
        if frame().mobile && (weeks - week) as f32 * step < 28. * frame().text {
            continue;
        }
        face = face.child(
            label(sumiya_i18n::month_short(month), figures(12., 450.), c.ink3)
                .nowrap()
                .absolute(gutter + step * week as f32, 0.)
                .a11y_hidden(),
        );
    }
    for weekday in [0, 2, 4] {
        face = face.child(
            row()
                .absolute(0., head + step * weekday as f32)
                .h(cell)
                .center_y()
                .a11y_hidden()
                .child(
                    label(
                        sumiya_i18n::weekday_short(weekday),
                        figures(11.5, 450.),
                        c.ink3,
                    )
                    .nowrap(),
                ),
        );
    }
    let mut grid = el()
        .key("days")
        .absolute(gutter, head)
        .size(step * weeks as f32 - gap, step * 7. - gap)
        .directional_focus();
    for (i, d) in days.iter().enumerate() {
        let day = d.day;
        let mut square = if day == today {
            ringed(d.level, (cell, cell))
        } else {
            patch(d.level, (cell, cell))
        }
        .absolute(step * (i / 7) as f32, step * (i % 7) as f32);
        if !frame().mobile {
            let press = press.clone();
            square = square
                .key(format!("day-{}", day.0))
                .role("button")
                .label(format!("{}, {}", d.name, d.detail))
                .help(d.name.clone())
                .help_row(d.detail.clone())
                .help_above()
                .focusable(true)
                .hover_border(c.ink)
                .cursor(Cursor::Pointer)
                .on_press(move |ui: &mut crate::Ui| press(ui, day));
        }
        grid = grid.child(square);
    }
    face.child(grid)
}
/// What the shades mean, from less to more.
pub fn heat_legend(less: impl Into<Cow<'static, str>>, more: impl Into<Cow<'static, str>>) -> El {
    let c = p();
    let mut line = row().gap(4.).center_y().a11y_hidden();
    line = line.child(label(less, body(11.5, 450.), c.ink3).nowrap().mr(3.));
    for level in 0..=LEVELS {
        line = line.child(patch(level, (11., 11.)));
    }
    line.child(label(more, body(11.5, 450.), c.ink3).nowrap().ml(3.))
}

pub fn hour(day: usize, hour: usize, value: u64) -> (String, String) {
    let name = sumiya_i18n::t_args(
        "statistics-hour-of",
        &[
            ("weekday", &sumiya_i18n::weekday_name(day as u32)),
            ("from", &hour.to_string()),
            ("to", &(hour + 1).to_string()),
        ],
    );
    let detail = if value == 0 {
        sumiya_i18n::t("statistics-nothing").into_owned()
    } else {
        sumiya_i18n::duration(value)
    };
    (name, detail)
}

/// Hours of the day across, days of the week down.
pub fn hours(key: &str, title: String, seconds: &[[u64; 24]; 7], width: f32) -> El {
    let c = p();
    let gutter = heat_gutter();
    let gap = 2.;
    let wide = crisp(((width - gutter + gap) / 24. - gap).clamp(6., 40.));
    let tall = (20. * frame().text).round().min(wide.max(16.));
    let foot = (20. * frame().text).round();
    let flat: Vec<u64> = seconds.iter().flatten().copied().collect();
    let shades = levels(&flat);
    let best = (0..flat.len())
        .rev()
        .max_by_key(|i| flat[*i])
        .filter(|i| flat[*i] > 0);
    let mut face = el()
        .key(key.to_owned())
        .role("figure")
        .label(title)
        .size(gutter + (wide + gap) * 24. - gap, (tall + gap) * 7. + foot);
    for day in 0..7u32 {
        face = face.child(
            row()
                .absolute(0., (tall + gap) * day as f32)
                .h(tall)
                .center_y()
                .a11y_hidden()
                .child(
                    label(sumiya_i18n::weekday_short(day), figures(11.5, 450.), c.ink3).nowrap(),
                ),
        );
    }
    let every = if (wide + gap) * 3. < 34. * frame().text {
        6
    } else {
        3
    };
    for hour in (0..24).step_by(every) {
        face = face.child(
            label(format!("{hour}"), figures(12., 450.), c.ink3)
                .nowrap()
                .absolute(gutter + (wide + gap) * hour as f32, (tall + gap) * 7. + 3.)
                .a11y_hidden(),
        );
    }
    let mut grid = el()
        .key("hours")
        .absolute(gutter, 0.)
        .size((wide + gap) * 24. - gap, (tall + gap) * 7. - gap)
        .directional_focus();
    for (i, value) in flat.iter().enumerate() {
        let (day, at) = (i / 24, i % 24);
        let mut square = if Some(i) == best {
            spot((wide, tall))
        } else {
            patch(shades[i], (wide, tall))
        }
        .absolute((wide + gap) * at as f32, (tall + gap) * day as f32);
        if !frame().mobile {
            let (name, detail) = hour(day, at, *value);
            square = square
                .key(format!("hour-{i}"))
                .role("img")
                .label(format!("{name}, {detail}"))
                .help(name)
                .help_row(detail)
                .help_above()
                .focusable(true);
        }
        grid = grid.child(square);
    }
    face.child(grid)
}

/// What a press on something does.
pub type Press = Box<dyn Fn(&mut crate::Ui, &mut Tx)>;
/// One line of a list of proportions.
pub struct Part {
    pub key: String,
    pub name: String,
    pub value: String,
    /// Said in smaller print after the name.
    pub detail: String,
    pub amount: f64,
    /// Something to draw before the name.
    pub lead: Option<El>,
    pub press: Option<Press>,
}
/// Names with a bar each, compared with the longest. The first is the one to look at.
pub fn parts(key: &str, title: String, list: Vec<Part>) -> El {
    let most = list
        .iter()
        .map(|x| x.amount)
        .fold(f64::MIN_POSITIVE, f64::max);
    let mut face = col()
        .key(key.to_owned())
        .role("list")
        .label(title)
        .w_full()
        .gap(dense(12., 9., 6.));
    for (i, entry) in list.into_iter().enumerate() {
        face = face.child(part(entry, most, i == 0));
    }
    face
}

/// One row, also used to build only the visible rows of a long chart.
pub fn part(part: Part, most: f64, first: bool) -> El {
    let c = p();
    let share = (part.amount / most.max(f64::MIN_POSITIVE)) as f32;
    let mut words = row().w_full().gap(8.).items_baseline().child(
        label(part.name.clone(), body(13., 560.), c.ink)
            .truncate()
            .shrink()
            .help_when_truncated(part.name.clone()),
    );
    if !part.detail.is_empty() {
        words = words.child(
            label(part.detail.clone(), body(12., 450.), c.ink3)
                .truncate()
                .shrink(),
        );
    }
    words = words
        .child(el().grow(1.).min_w(4.))
        .child(label(part.value.clone(), figures(14., 550.), c.ink2).nowrap());
    let bar = el()
        .w_full()
        .h(4.)
        .radius(2.)
        .fill(c.raised)
        .a11y_hidden()
        .child(
            el().h(4.)
                .w_frac(share.clamp(0.004, 1.))
                .radius(2.)
                .fill(if first { c.accent } else { c.ink3 })
                .border(if first && !c.dark { 0.5 } else { 0. }, c.accent_ink),
        );
    let mut line = row()
        .key(part.key.clone())
        .w_full()
        .gap(11.)
        .center_y()
        .role("listitem")
        .label(if part.detail.is_empty() {
            format!("{}, {}", part.name, part.value)
        } else {
            format!("{}, {}, {}", part.name, part.detail, part.value)
        });
    line = line.children(part.lead).child(
        col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(5.)
            .child(words)
            .child(bar),
    );
    if let Some(press) = part.press {
        line = line
            .role("link")
            .min_h(touch(0., 48.))
            .press(c.press)
            .focusable(true)
            .radius(3.)
            .cursor(Cursor::Pointer)
            .on_press(move |ui: &mut crate::Ui, tx: &mut Tx| press(ui, tx));
    }
    line
}

/// A whole cut in pieces, each named under it.
pub fn whole(key: &str, title: String, pieces: &[(String, u64, u8)], width: f32) -> El {
    let c = p();
    let sum = pieces.iter().map(|x| x.1).sum::<u64>().max(1);
    let shown = pieces.iter().filter(|x| x.1 > 0).count().max(1);
    let room = width - 2. * (shown as f32 - 1.);
    let mut bar = row().w_full().h(12.).gap(2.).a11y_hidden();
    let mut names = row().w_full().gaps(6., 18.).flex_wrap();
    for (name, amount, level) in pieces {
        let part = *amount as f32 / sum as f32;
        if *amount > 0 {
            bar = bar.child(patch(*level, (crisp((room * part).max(2.)), 12.)));
        }
        names = names.child(
            row()
                .role("listitem")
                .label(format!("{name}, {}", sumiya_i18n::number(*amount as f64)))
                .gap(7.)
                .center_y()
                .child(patch(*level, (10., 10.)).a11y_hidden())
                .child(label(name.clone(), body(12.5, 480.), c.ink2).nowrap())
                .child(
                    label(
                        sumiya_i18n::number(*amount as f64),
                        figures(13.5, 600.),
                        c.ink,
                    )
                    .nowrap(),
                ),
        );
    }
    col()
        .key(key.to_owned())
        .role("list")
        .label(title)
        .w_full()
        .gap(12.)
        .child(bar)
        .child(names)
}

/// The course of something in the space of a word.
pub fn spark(values: &[f64], size: (f32, f32)) -> El {
    let c = p();
    let top = values.iter().copied().fold(0., f64::max);
    if values.len() < 2 || top <= 0. {
        return el().size(size.0, size.1).a11y_hidden();
    }
    let step = (size.0 - 4.) / (values.len() - 1) as f32;
    let points: Vec<[f32; 2]> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            [
                2. + step * i as f32,
                2. + (size.1 - 4.) * (1. - (v / top) as f32),
            ]
        })
        .collect();
    let end = points[points.len() - 1];
    let shape =
        Shape::new()
            .stroke(points, 1.5, c.ink3)
            .line(end, end, 5., LineCap::Round, c.accent);
    el().size(size.0, size.1).shape(shape).a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn scales_are_round() {
        for (max, wanted, step, top) in [
            (0., 4, 1., 1.),
            (7., 4, 2., 8.),
            (100., 4, 50., 100.),
            (1234., 4, 500., 1500.),
            (3., 5, 1., 3.),
        ] {
            let s = Scale::new(max, wanted);
            assert_eq!((s.step, s.top()), (step, top), "{max}");
        }
        let hour = Scale::time(5000., 4);
        assert_eq!((hour.step, hour.top()), (1800., 5400.));
        assert_eq!(Scale::time(0., 4).top(), 60.);
        assert_eq!(Scale::time(4e7, 4).step % 86_400., 0.);
        assert_eq!(
            Scale::new(10., 2).ticks().collect::<Vec<_>>(),
            [0., 5., 10.]
        );
    }
    #[test]
    fn labels_never_touch() {
        assert_eq!(thin(12, 40., 30.), 1);
        assert_eq!(thin(31, 10., 28.), 3);
        assert_eq!(thin(365, 2.5, 40.), 20);
        assert_eq!(thin(0, 0., 10.), 1);
    }
    #[test]
    fn months_stand_over_their_first_week() {
        let monday = Day::from_civil(2025, 12, 22);
        let days: Vec<Day> = (0..7 * 12).map(|n| monday.plus(n)).collect();
        // December has two weeks left: January follows too closely and wins.
        assert_eq!(month_marks(&days, 3), [(2, 1), (6, 2), (10, 3)]);
        assert_eq!(month_marks(&days, 1), [(0, 12), (2, 1), (6, 2), (10, 3)]);
    }
    #[test]
    fn a_calendar_always_fits() {
        for width in [200., 420., 700., 900., 1400.] {
            let (cell, gap, weeks) = heat_shape(width, 53);
            assert!((9. ..=24.).contains(&cell) && weeks >= 1);
            assert!(
                heat_gutter() + (cell + gap) * weeks as f32 - gap <= width,
                "{width}"
            );
        }
        assert_eq!(heat_shape(900., 53).2, 53);
    }
    proptest! {
        #[test]
        fn a_scale_holds_its_values(max in 0f64..1e9, wanted in 1usize..9) {
            for s in [Scale::new(max, wanted), Scale::time(max, wanted)] {
                prop_assert!(s.top() >= max * 0.999_99);
                prop_assert!(s.steps <= wanted.max(1) + 1, "{} steps for {max}", s.steps);
                prop_assert!((0. ..=1.).contains(&s.fraction(max)));
            }
        }
        #[test]
        fn more_is_never_paler(mut values in prop::collection::vec(0u64..1000, 1..60)) {
            values.sort_unstable();
            let shades = levels(&values);
            prop_assert!(shades.windows(2).all(|w| w[0] <= w[1]));
            prop_assert!(values.iter().zip(&shades).all(|(v, s)| (*v == 0) == (*s == 0) && *s <= LEVELS));
        }
    }
}
