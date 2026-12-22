//! How a source is doing, in words and numbers.
use crate::kit::*;
use sumiya_core::{SourceHealth, Timestamp};
use sumiya_i18n::{number, relative, t, t_args};

/// Slower than this is worth a word.
const SLOW: u32 = 3000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Good,
    Slow,
    /// It has not been asked yet.
    Unknown,
    /// Failed the last time, though it worked not long ago.
    Shaky,
    Bad,
}
impl Verdict {
    pub fn of(h: &SourceHealth) -> Self {
        let failing = match (h.last_success, h.last_failure) {
            (None, None) => return Self::Unknown,
            (_, None) => false,
            (None, Some(_)) => return Self::Bad,
            (Some(good), Some(bad)) => bad > good,
        };
        if failing {
            let since = h
                .last_success
                .map_or(i64::MAX, |good| Timestamp::now().since(good));
            return if since > 86_400 {
                Self::Bad
            } else {
                Self::Shaky
            };
        }
        if h.latency_ms.is_some_and(|ms| ms > SLOW) {
            Self::Slow
        } else {
            Self::Good
        }
    }
    pub fn is_trouble(self) -> bool {
        matches!(self, Self::Shaky | Self::Bad)
    }
    pub fn name(self) -> Cow<'static, str> {
        t(match self {
            Self::Good => "sources-health-good",
            Self::Slow => "sources-health-slow",
            Self::Unknown => "sources-health-unknown",
            Self::Shaky => "sources-health-shaky",
            Self::Bad => "sources-health-bad",
        })
    }
    pub fn color(self) -> Color {
        let c = p();
        match self {
            Self::Good => c.success,
            Self::Slow | Self::Shaky => c.accent_ink,
            Self::Unknown => c.ink3,
            Self::Bad => c.danger,
        }
    }
}
/// Milliseconds as people say them: `320 ms`, `7,2 s`.
pub fn latency(ms: u32) -> String {
    if ms < 1000 {
        t_args("latency-ms", &[("time", &number(f64::from(ms)))])
    } else {
        t_args(
            "latency-s",
            &[("time", &number((f64::from(ms) / 100.).round() / 10.))],
        )
    }
}
/// A failure kept as a key only: its numbers are gone, so messages that need them give
/// way to a plainer one.
pub fn past_error(key: &str) -> String {
    let plain = sumiya_i18n::current().variables(key).is_empty();
    t(if plain {
        key
    } else if key.contains("rate-limited") {
        "error-rate-limited"
    } else {
        "error-network"
    })
    .into_owned()
}
/// One line about it: the verdict, then the number or the moment that matters most.
pub fn line(h: &SourceHealth) -> String {
    let verdict = Verdict::of(h);
    let more = match verdict {
        Verdict::Good | Verdict::Slow => h
            .latency_ms
            .map(|ms| t_args("sources-answers-in", &[("time", &latency(ms))])),
        Verdict::Shaky | Verdict::Bad => h
            .last_success
            .map(|at| t_args("sources-last-success", &[("date", &relative(at))])),
        Verdict::Unknown => None,
    };
    match more {
        Some(more) => format!("{} · {more}", verdict.name()),
        None => verdict.name().into_owned(),
    }
}
/// Each verdict has a shape of its own: colours alone would not tell them apart.
pub fn dot(verdict: Verdict) -> El {
    let ink = verdict.color();
    let mark = match verdict {
        Verdict::Good => el().size(8., 8.).radius(4.).fill(ink),
        Verdict::Unknown => el().size(8., 8.).radius(4.).border(1.5, ink),
        Verdict::Slow => icon(&icons::CLOCK, 14.).color(ink),
        Verdict::Shaky => icon(&icons::WARNING, 14.).color(ink),
        Verdict::Bad => icon(&icons::CLOSE, 14.).color(ink),
    };
    row().size(14., 14.).center().a11y_hidden().child(mark)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn verdicts() {
        let now = Timestamp::now();
        let ago = |hours: u64| Some(now.minus(Duration::from_secs(hours * 3600)));
        let h = |good, bad, latency_ms| SourceHealth {
            last_success: good,
            last_failure: bad,
            latency_ms,
            ..SourceHealth::default()
        };
        assert_eq!(Verdict::of(&h(None, None, None)), Verdict::Unknown);
        assert_eq!(Verdict::of(&h(ago(1), None, Some(300))), Verdict::Good);
        assert_eq!(
            Verdict::of(&h(ago(1), ago(5), Some(300))),
            Verdict::Good,
            "it has recovered"
        );
        assert_eq!(Verdict::of(&h(ago(1), None, Some(7000))), Verdict::Slow);
        assert_eq!(Verdict::of(&h(ago(3), ago(1), None)), Verdict::Shaky);
        assert_eq!(Verdict::of(&h(ago(40), ago(1), None)), Verdict::Bad);
        assert_eq!(Verdict::of(&h(None, ago(1), None)), Verdict::Bad);
    }
    #[test]
    fn old_errors_do_not_show_holes() {
        for key in [
            "error-source-down",
            "error-rate-limited-for",
            "error-challenge",
            "error-timeout",
        ] {
            let text = past_error(key);
            assert!(
                !text.contains('{') && !text.contains("$") && !text.is_empty(),
                "{text}"
            );
        }
    }
}
