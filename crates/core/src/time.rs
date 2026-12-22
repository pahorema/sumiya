use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch, UTC.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Timestamp(pub i64);

impl Timestamp {
    pub fn now() -> Self {
        Self(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
        )
    }
    pub const fn get(self) -> i64 {
        self.0
    }
    pub const fn plus(self, d: Duration) -> Self {
        Self(self.0 + d.as_secs() as i64)
    }
    pub const fn minus(self, d: Duration) -> Self {
        Self(self.0 - d.as_secs() as i64)
    }
    /// Seconds from `earlier` to this moment, never negative.
    pub fn since(self, earlier: Self) -> i64 {
        (self.0 - earlier.0).max(0)
    }
    /// The civil day this moment falls on, `offset` seconds east of UTC.
    pub fn day(self, offset: i32) -> Day {
        Day((self.0 + i64::from(offset)).div_euclid(86_400) as i32)
    }
}

/// A civil day, counted from 1 January 1970.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Day(pub i32);

impl Day {
    /// Year, month (1–12), day (1–31). Howard Hinnant's `civil_from_days`.
    pub fn civil(self) -> (i32, u32, u32) {
        let z = i64::from(self.0) + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        ((yoe + era * 400 + i64::from(m <= 2)) as i32, m, d)
    }
    pub fn from_civil(year: i32, month: u32, day: u32) -> Self {
        let y = i64::from(year) - i64::from(month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let mp = i64::from(if month > 2 { month - 3 } else { month + 9 });
        let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Self((era * 146_097 + doe - 719_468) as i32)
    }
    /// Monday is zero.
    pub fn weekday(self) -> u32 {
        (self.0 + 3).rem_euclid(7) as u32
    }
    /// The moment this day starts, `offset` seconds east of UTC.
    pub fn start(self, offset: i32) -> Timestamp {
        Timestamp(i64::from(self.0) * 86_400 - i64::from(offset))
    }
    pub const fn plus(self, days: i32) -> Self {
        Self(self.0 + days)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    #[test]
    fn known_days() {
        assert_eq!(Day(0).civil(), (1970, 1, 1));
        assert_eq!(Day(0).weekday(), 3);
        assert_eq!(Day::from_civil(2026, 12, 21).weekday(), 0);
        assert_eq!(Timestamp(86_399).day(3600), Day(1));
    }
    proptest! {
        #[test]
        fn civil_round_trip(d in -200_000..200_000i32) {
            let (y, m, day) = Day(d).civil();
            prop_assert_eq!(Day::from_civil(y, m, day), Day(d));
            prop_assert!((1..=12).contains(&m) && (1..=31).contains(&day));
        }
    }
}
