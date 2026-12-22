//! Which days the statistics are about, and how they are cut into marks of a chart.
use crate::screens::feed;
use sumiya_core::Day;
use sumiya_library::{ActivityDay, StatsRange};
use sumiya_services::statistics::Period as Named;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Week,
    Month,
    Year,
    All,
    Custom,
}
impl Kind {
    pub const ALL: [Self; 5] = [Self::Week, Self::Month, Self::Year, Self::All, Self::Custom];
    pub fn key(self) -> &'static str {
        match self {
            Self::Week => "statistics-week",
            Self::Month => "statistics-month",
            Self::Year => "statistics-year",
            Self::All => "statistics-all",
            Self::Custom => "statistics-custom",
        }
    }
}

/// The stretch of time on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Period {
    pub kind: Kind,
    pub from: Day,
    pub to: Day,
}
impl Period {
    /// The one of its kind that holds `day`.
    pub fn around(kind: Kind, day: Day) -> Self {
        let (from, to) = match kind {
            Kind::Week => {
                let monday = day.plus(-(day.weekday() as i32));
                (monday, monday.plus(6))
            }
            Kind::Month => Named::of(day, true).days(),
            Kind::Year => Named::of(day, false).days(),
            Kind::All | Kind::Custom => (day, day),
        };
        Self { kind, from, to }
    }
    pub fn custom(from: Day, to: Day) -> Self {
        Self {
            kind: Kind::Custom,
            from: from.min(to),
            to: from.max(to),
        }
    }
    pub fn step(self, by: i32) -> Self {
        match self.kind {
            Kind::All => self,
            Kind::Custom => {
                let length = self.to.0 - self.from.0 + 1;
                Self {
                    from: self.from.plus(by * length),
                    to: self.to.plus(by * length),
                    ..self
                }
            }
            _ if by < 0 => Self::around(self.kind, self.from.plus(-1)),
            _ => Self::around(self.kind, self.to.plus(1)),
        }
    }
    pub fn holds(&self, day: Day) -> bool {
        self.kind == Kind::All || (self.from <= day && day <= self.to)
    }
    /// What to ask for. Days still to come are left out, so that the comparison with the
    /// days before is a fair one.
    pub fn range(&self, today: Day) -> StatsRange {
        if self.kind == Kind::All {
            return StatsRange::default();
        }
        StatsRange::days(self.from, self.to.min(today).max(self.from))
    }
    pub fn title(&self) -> String {
        match self.kind {
            Kind::Month => feed::capital(&sumiya_i18n::month_year(self.from)),
            Kind::Year => self.from.civil().0.to_string(),
            Kind::All => sumiya_i18n::t("statistics-all").into_owned(),
            Kind::Week | Kind::Custom => feed::days(self.from, self.to),
        }
    }
    /// The year or the month that can be told back.
    pub fn told(&self, today: Day) -> Named {
        match self.kind {
            Kind::Month => Named::of(self.from, true),
            Kind::All => Named::of(today, false),
            _ => Named::of(self.to.min(today), false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grain {
    Day,
    Week,
    Month,
    Year,
}
impl Grain {
    pub fn key(self) -> &'static str {
        match self {
            Self::Day => "statistics-days",
            Self::Week => "statistics-weeks",
            Self::Month => "statistics-months",
            Self::Year => "statistics-years",
        }
    }
    /// The first day of the mark this day belongs to.
    fn start(self, day: Day) -> Day {
        match self {
            Self::Day => day,
            Self::Week => day.plus(-(day.weekday() as i32)),
            Self::Month => {
                let (y, m, _) = day.civil();
                Day::from_civil(y, m, 1)
            }
            Self::Year => Day::from_civil(day.civil().0, 1, 1),
        }
    }
    fn next(self, start: Day) -> Day {
        match self {
            Self::Day => start.plus(1),
            Self::Week => start.plus(7),
            Self::Month => self.start(start.plus(31)),
            Self::Year => self.start(start.plus(366)),
        }
    }
}
/// The cuts that make sense for this many days, from the finest. Never a single mark
/// unless there is nothing else, never more than can be told apart.
pub fn grains(from: Day, to: Day) -> Vec<Grain> {
    let days = to.0 - from.0 + 1;
    let mut out = Vec::new();
    for (grain, least, most) in [
        (Grain::Day, 1, 400),
        (Grain::Week, 15, 1100),
        (Grain::Month, 60, 40_000),
        (Grain::Year, 400, i32::MAX),
    ] {
        if (least..=most).contains(&days) {
            out.push(grain);
        }
    }
    out
}
/// The one to begin with.
pub fn usual(from: Day, to: Day) -> Grain {
    match to.0 - from.0 + 1 {
        ..=45 => Grain::Day,
        46..=200 => Grain::Week,
        201..=2200 => Grain::Month,
        _ => Grain::Year,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub from: Day,
    /// The last day, inside the period.
    pub to: Day,
    pub seconds: u64,
    pub pages: u64,
    pub chapters: u32,
}
/// One point for every piece of the period, quiet ones included.
pub fn series(days: &[ActivityDay], from: Day, to: Day, grain: Grain) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::new();
    let mut start = grain.start(from);
    while start <= to {
        let next = grain.next(start);
        out.push(Point {
            from: start.max(from),
            to: next.plus(-1).min(to),
            seconds: 0,
            pages: 0,
            chapters: 0,
        });
        start = next;
    }
    let mut at = 0;
    for d in days.iter().filter(|d| d.day >= from && d.day <= to) {
        while out.get(at).is_some_and(|x| x.to < d.day) {
            at += 1;
        }
        if let Some(x) = out.get_mut(at) {
            x.seconds += d.seconds;
            x.pages += u64::from(d.pages);
            x.chapters += d.chapters;
        }
    }
    out
}

/// How something changed, as a signed percentage. Nothing when it did not, when there is
/// nothing to compare with, or when the number already says that there was nothing.
pub fn change(now: f64, before: f64) -> Option<String> {
    if before <= 0. || now <= 0. {
        return None;
    }
    let part = (now - before) / before;
    if part.abs() < 0.005 {
        return None;
    }
    let shown = sumiya_i18n::percent(part.abs().min(99.));
    Some(if part > 0. {
        format!("+{shown}")
    } else {
        format!("−{shown}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn periods_step_through_the_calendar() {
        let day = Day::from_civil(2026, 12, 21);
        let week = Period::around(Kind::Week, day);
        assert_eq!((week.from, week.to), (day, day.plus(6)));
        assert_eq!(week.step(-1).to, day.plus(-1));
        let month = Period::around(Kind::Month, day);
        assert_eq!(month.step(1).from, Day::from_civil(2027, 1, 1));
        assert_eq!(month.step(-1).step(1), month);
        let own = Period::custom(day, day.plus(-9));
        assert_eq!(
            (own.step(-1).from, own.step(-1).to),
            (day.plus(-19), day.plus(-10))
        );
        // Only as many days before as have gone by.
        assert_eq!(
            month.range(day),
            StatsRange::days(Day::from_civil(2026, 12, 1), day)
        );
        assert_eq!(Period::around(Kind::Year, day).told(day), Named::Year(2026));
        assert_eq!(month.told(day), Named::Month(2026, 12));
    }
    #[test]
    fn changes_are_told_with_their_sign() {
        let _turn = crate::speak("it");
        assert_eq!(change(150., 100.).as_deref(), Some("+50%"));
        assert_eq!(change(75., 100.).as_deref(), Some("−25%"));
        assert_eq!(change(100., 100.), None);
        assert_eq!(change(10., 0.), None);
        assert_eq!(change(0., 10.), None);
    }
    proptest! {
        #[test]
        fn every_day_counts_once(from in 19_000..21_000i32, length in 1..1500i32, seed in 0..7i32) {
            let (from, to) = (Day(from), Day(from + length - 1));
            let days: Vec<ActivityDay> = (from.0..=to.0)
                .filter(|d| (d + seed) % 3 != 0)
                .map(|d| ActivityDay { day: Day(d), seconds: d as u64 % 100, pages: 2, chapters: 1, intensity: 1 })
                .collect();
            let sum: u64 = days.iter().map(|d| d.seconds).sum();
            for grain in [Grain::Day, Grain::Week, Grain::Month, Grain::Year] {
                let points = series(&days, from, to, grain);
                prop_assert_eq!(points.iter().map(|x| x.seconds).sum::<u64>(), sum);
                prop_assert_eq!(points.iter().map(|x| x.chapters as usize).sum::<usize>(), days.len());
                prop_assert_eq!(points[0].from, from);
                prop_assert_eq!(points[points.len() - 1].to, to);
                prop_assert!(points.windows(2).all(|w| w[0].to.plus(1) == w[1].from));
            }
            prop_assert!(grains(from, to).contains(&usual(from, to)));
        }
    }
}
