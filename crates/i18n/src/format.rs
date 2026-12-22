//! Dates, sizes and other values, written the way the current language does.
use crate::{Locale, local_offset};
use sumiya_core::{Day, Timestamp};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

impl Locale {
    fn date_with(&self, key: &str, day: Day) -> String {
        let (year, month, number) = day.civil();
        let named = |kind: &str, n: u32| self.text(&format!("{kind}-{n}"));
        let weekday = day.weekday() + 1;
        self.format(
            key,
            &[
                ("day", &number.to_string()),
                ("day2", &format!("{number:02}")),
                ("month", &named("month", month)),
                ("month-short", &named("month-short", month)),
                ("month2", &format!("{month:02}")),
                ("year", &year.to_string()),
                ("weekday", &named("weekday", weekday)),
            ],
        )
    }
    fn time(&self, moment: Timestamp, offset: i32) -> String {
        let seconds = (moment.0 + i64::from(offset)).rem_euclid(DAY);
        self.format(
            "format-time",
            &[
                ("hour", &(seconds / HOUR).to_string()),
                ("minute", &format!("{:02}", seconds % HOUR / MINUTE)),
            ],
        )
    }
    /// `offsets` are the seconds east of UTC at the moment and now.
    fn relative(&self, moment: Timestamp, now: Timestamp, offsets: (i32, i32)) -> String {
        let gone = now.0 - moment.0;
        let (day, today) = (moment.day(offsets.0), now.day(offsets.1));
        let (past, distance) = (gone >= 0, gone.abs());
        let count = |key, n: i64| self.format(key, &[("count", &n.to_string())]);
        if distance < MINUTE {
            return self.text("relative-now").into_owned();
        }
        if distance < HOUR {
            let key = if past {
                "relative-minutes"
            } else {
                "relative-in-minutes"
            };
            return count(key, distance / MINUTE);
        }
        // From here on the calendar counts, not the hours: yesterday evening is yesterday.
        match today.0 - day.0 {
            0 => {
                let key = if past {
                    "relative-hours"
                } else {
                    "relative-in-hours"
                };
                count(key, distance / HOUR)
            }
            1 => self.text("relative-yesterday").into_owned(),
            -1 => self.text("relative-tomorrow").into_owned(),
            days @ 2..=6 => count("relative-days", i64::from(days)),
            days @ -6..=-2 => count("relative-in-days", i64::from(-days)),
            _ if day.civil().0 == today.civil().0 => self.date_with("format-day-month", day),
            _ => self.date_with("format-date", day),
        }
    }
    pub(crate) fn duration(&self, seconds: u64) -> String {
        let (minutes, hours) = (seconds / 60, seconds / 3600);
        let (key, big, small) = match seconds {
            0..60 => return self.format("duration-seconds", &[("count", &seconds.to_string())]),
            60..3600 => return self.format("duration-minutes", &[("count", &minutes.to_string())]),
            // Minutes mean nothing beside days.
            3600..172_800 => ("duration-hours", hours, minutes % 60),
            _ => ("duration-days", hours / 24, hours % 24),
        };
        let big = self.number(big as f64, 0);
        if small == 0 {
            self.format(key, &[("count", &big)])
        } else {
            let key = format!("{key}-and");
            self.format(&key, &[("count", &big), ("rest", &small.to_string())])
        }
    }
    pub(crate) fn bytes(&self, bytes: u64) -> String {
        const UNITS: [&str; 5] = ["size-b", "size-kb", "size-mb", "size-gb", "size-tb"];
        let (mut value, mut unit) = (bytes as f64, 0);
        // Stop before 1000, not 1024, so that there are never four digits.
        while value >= 999.5 && unit + 1 < UNITS.len() {
            value /= 1024.;
            unit += 1;
        }
        let decimals = usize::from(unit > 0 && value < 99.95);
        self.format(UNITS[unit], &[("size", &self.number(value, decimals))])
    }
    fn language(&self, code: &str) -> String {
        let code = code.trim().replace('_', "-");
        let lower = code.to_ascii_lowercase();
        let find = |code: &str| self.known(&format!("lang-{code}"));
        if matches!(lower.as_str(), "" | "all" | "multi" | "mul") {
            return self.text("lang-all").into_owned();
        }
        if let Some(name) = find(&lower) {
            return name.into_owned();
        }
        // An unknown variant of a known language: Spanish (AR).
        match lower.split_once('-') {
            Some((base, _)) => match find(base) {
                Some(name) => format!("{name} ({})", &code[base.len() + 1..]),
                None => code,
            },
            None => code,
        }
    }
    fn list(&self, items: &[&str]) -> String {
        match items {
            [] => String::new(),
            [one] => (*one).to_owned(),
            [first @ .., last] => {
                let first = first.join(&self.text("list-separator"));
                self.format("list-and", &[("first", &first), ("last", last)])
            }
        }
    }
}

fn here() -> &'static Locale {
    crate::current()
}

/// `1.234,5`
pub fn number(value: f64) -> String {
    here().number(value, 2)
}
/// `45%` for 0.45. Work in progress never reads 100%.
pub fn percent(fraction: impl Into<f64>) -> String {
    let fraction: f64 = fraction.into();
    let mut whole = (fraction * 100.).round();
    if whole == 100. && fraction < 1. {
        whole = 99.;
    }
    here().format("format-percent", &[("value", &here().number(whole, 0))])
}
/// `1,5 GB`
pub fn bytes(bytes: u64) -> String {
    here().bytes(bytes)
}
/// `1,5 MB/s`
pub fn rate(bytes_per_second: u64) -> String {
    here().format(
        "size-per-second",
        &[("size", &here().bytes(bytes_per_second))],
    )
}
/// `2 h 15 min`
pub fn duration(seconds: u64) -> String {
    here().duration(seconds)
}
/// `21 dicembre 2026`, in local time.
pub fn date(moment: Timestamp) -> String {
    day(moment.day(local_offset(moment)))
}
/// The same for a day of a calendar.
pub fn day(day: Day) -> String {
    here().date_with("format-date", day)
}
/// `lunedì 21 dicembre`
pub fn weekday_date(day: Day) -> String {
    here().date_with("format-weekday-date", day)
}
/// `21/12/2026`
pub fn date_short(moment: Timestamp) -> String {
    here().date_with("format-date-short", moment.day(local_offset(moment)))
}
/// `dicembre 2026`
pub fn month_year(day: Day) -> String {
    here().date_with("format-month-year", day)
}
/// `18:05`
pub fn time(moment: Timestamp) -> String {
    here().time(moment, local_offset(moment))
}
/// `21 dicembre 2026, 18:05`
pub fn date_time(moment: Timestamp) -> String {
    here().format(
        "format-date-time",
        &[("date", &date(moment)), ("time", &time(moment))],
    )
}
/// `5 minuti fa`, `ieri`, and the date once a week has gone by.
pub fn relative(moment: Timestamp) -> String {
    let now = Timestamp::now();
    here().relative(moment, now, (local_offset(moment), local_offset(now)))
}
/// 1 to 12.
pub fn month_name(month: u32) -> std::borrow::Cow<'static, str> {
    here().text(&format!("month-{}", month.clamp(1, 12)))
}
pub fn month_short(month: u32) -> std::borrow::Cow<'static, str> {
    here().text(&format!("month-short-{}", month.clamp(1, 12)))
}
/// 0 is Monday, as in [`Day::weekday`].
pub fn weekday_name(weekday: u32) -> std::borrow::Cow<'static, str> {
    here().text(&format!("weekday-{}", weekday.min(6) + 1))
}
pub fn weekday_short(weekday: u32) -> std::borrow::Cow<'static, str> {
    here().text(&format!("weekday-short-{}", weekday.min(6) + 1))
}
/// The name of a language in the current one: `Portoghese (Brasile)` for `pt-BR`. Sources
/// for many languages say `all` or `multi`.
pub fn language_name(code: &str) -> String {
    here().language(code)
}
/// `Azione, Commedia e Dramma`
pub fn list(items: &[&str]) -> String {
    here().list(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EN, IT, embedded};

    #[test]
    fn relative_moments() {
        // 21 December 2026, 10:00 in Rome.
        let (now, hour) = (
            Timestamp(Day::from_civil(2026, 12, 21).0 as i64 * DAY + 9 * HOUR),
            3600,
        );
        let say = |tag, ago: i64| embedded(tag).relative(Timestamp(now.0 - ago), now, (hour, hour));
        for (ago, it, en) in [
            (5, "adesso", "just now"),
            (-5, "adesso", "just now"),
            (60, "1 minuto fa", "1 minute ago"),
            (59 * MINUTE, "59 minuti fa", "59 minutes ago"),
            (HOUR, "1 ora fa", "1 hour ago"),
            (10 * HOUR, "10 ore fa", "10 hours ago"),
            (11 * HOUR, "ieri", "yesterday"),
            (40 * HOUR, "2 giorni fa", "2 days ago"),
            (9 * DAY, "12 dicembre", "12 December"),
            (400 * DAY, "16 novembre 2025", "16 November 2025"),
            (-3 * HOUR, "tra 3 ore", "in 3 hours"),
            (-DAY, "domani", "tomorrow"),
            (-3 * DAY, "tra 3 giorni", "in 3 days"),
        ] {
            assert_eq!((say(IT, ago), say(EN, ago)), (it.to_owned(), en.to_owned()));
        }
    }
    #[test]
    fn sizes_and_durations() {
        let (it, en) = (embedded(IT), embedded(EN));
        for (bytes, a, b) in [
            (0, "0 byte", "0 bytes"),
            (1, "1 byte", "1 byte"),
            (1000, "1 kB", "1 KB"),
            (1_600_000, "1,5 MB", "1.5 MB"),
            (150 << 20, "150 MB", "150 MB"),
            (3 << 30, "3 GB", "3 GB"),
            (u64::MAX, "16.777.216 TB", "16,777,216 TB"),
        ] {
            assert_eq!(
                (it.bytes(bytes), en.bytes(bytes)),
                (a.to_owned(), b.to_owned())
            );
        }
        for (seconds, text) in [
            (0, "0 s"),
            (59, "59 s"),
            (60, "1 min"),
            (3600, "1 h"),
            (8100, "2 h 15 min"),
            (172_800, "2 giorni"),
            (3 * 86_400 + 5 * 3600, "3 giorni e 5 h"),
        ] {
            assert_eq!(it.duration(seconds), text);
        }
    }
    #[test]
    fn languages_and_lists() {
        let it = embedded(IT);
        for (code, name) in [
            ("ja", "Giapponese"),
            ("pt-BR", "Portoghese (Brasile)"),
            ("zh_Hans", "Cinese semplificato"),
            ("all", "Più lingue"),
            ("es-AR", "Spagnolo (AR)"),
            ("xx", "xx"),
        ] {
            assert_eq!(it.language(code), name);
        }
        assert_eq!(
            it.list(&["Azione", "Commedia", "Dramma"]),
            "Azione, Commedia e Dramma"
        );
        assert_eq!(embedded(EN).list(&["A", "B"]), "A and B");
        assert_eq!(it.list(&[]), "");
        let day = Day::from_civil(2026, 12, 21);
        assert_eq!(
            it.date_with("format-weekday-date", day),
            "lunedì 21 dicembre"
        );
        assert_eq!(it.date_with("format-date-short", day), "21/12/2026");
        assert_eq!(it.time(Timestamp(0), 3600), "1:00");
    }
}
