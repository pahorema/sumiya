//! Local time. A session read in July and one read in January may be an hour apart from
//! UTC in different ways, so one offset for all of them is not enough.
use std::sync::{Mutex, PoisonError};
use sumiya_core::{Day, Timestamp};
use time::{OffsetDateTime, UtcOffset};

/// The offsets from UTC in force over the years, in seconds east.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    first: i32,
    /// When each following offset starts, in order.
    changes: Vec<(Timestamp, i32)>,
}

impl Zone {
    pub fn fixed(offset: i32) -> Self {
        Self {
            first: offset,
            changes: Vec::new(),
        }
    }
    /// The offsets of this computer from 2005 to two years from now.
    pub fn local() -> Self {
        let offset = |t: i64| {
            OffsetDateTime::from_unix_timestamp(t)
                .ok()
                .and_then(|t| UtcOffset::local_offset_at(t).ok())
                .map_or(0, UtcOffset::whole_seconds)
        };
        // Asking Windows a thousand times takes ten milliseconds, so the answer is kept
        // for the day, as long as the computer has not moved to another zone.
        static KEPT: Mutex<Option<(i64, Zone)>> = Mutex::new(None);
        let now = Timestamp::now();
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((day, zone)) = kept.as_ref()
            && *day == now.0 / 86_400
            && zone.offset(now) == offset(now.0)
        {
            return zone.clone();
        }
        let from = Day::from_civil(2005, 1, 1).start(0).0;
        let zone = Self::probe(from, now.0 + 2 * 366 * 86_400, offset);
        *kept = Some((now.0 / 86_400, zone.clone()));
        zone
    }
    fn probe(from: i64, to: i64, offset: impl Fn(i64) -> i32) -> Self {
        // No place changes its clock twice within three weeks and back.
        const STEP: i64 = 21 * 86_400;
        let first = offset(from);
        let mut changes = Vec::new();
        let (mut at, mut now) = (from, first);
        while at < to {
            let next = at + STEP;
            let then = offset(next);
            if then != now {
                let (mut before, mut after) = (at, next);
                while after - before > 1 {
                    let middle = before + (after - before) / 2;
                    if offset(middle) == now {
                        before = middle;
                    } else {
                        after = middle;
                    }
                }
                changes.push((Timestamp(after), then));
                now = then;
            }
            at = next;
        }
        Self { first, changes }
    }

    pub fn offset(&self, at: Timestamp) -> i32 {
        let after = self.changes.partition_point(|(from, _)| *from <= at);
        after
            .checked_sub(1)
            .map_or(self.first, |i| self.changes[i].1)
    }
    pub fn day(&self, at: Timestamp) -> Day {
        at.day(self.offset(at))
    }
    /// The hour of the day, 0 to 23.
    pub fn hour(&self, at: Timestamp) -> usize {
        ((at.0 + i64::from(self.offset(at))).rem_euclid(86_400) / 3600) as usize
    }
    /// The moment a civil day starts here.
    pub fn start(&self, day: Day) -> Timestamp {
        let guess = day.start(self.offset(day.start(0)));
        day.start(self.offset(guess))
    }
    pub fn today(&self) -> Day {
        self.day(Timestamp::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summer_time_moves_days_and_hours() {
        // Rome: from the last Sunday of March to that of October, at 01:00 UTC.
        let rome = |t: i64| {
            let (y, _, _) = Timestamp(t).day(0).civil();
            let last_sunday = |m: u32| {
                let last = Day::from_civil(y, m, 31);
                last.plus(-((last.weekday() as i32 + 1) % 7)).start(0).0 + 3600
            };
            if t >= last_sunday(3) && t < last_sunday(10) {
                7200
            } else {
                3600
            }
        };
        let zone = Zone::probe(
            Day::from_civil(2020, 1, 1).start(0).0,
            Day::from_civil(2027, 1, 1).start(0).0,
            rome,
        );
        assert_eq!(zone.changes.len(), 14);
        let summer = Timestamp(Day::from_civil(2026, 7, 1).start(0).0 + 22 * 3600 + 1800);
        let winter = Timestamp(Day::from_civil(2026, 12, 1).start(0).0 + 22 * 3600 + 1800);
        assert_eq!(
            (zone.day(summer).civil(), zone.hour(summer)),
            ((2026, 7, 2), 0)
        );
        assert_eq!(
            (zone.day(winter).civil(), zone.hour(winter)),
            ((2026, 12, 1), 23)
        );
        for (m, d) in [(3, 29), (3, 30), (10, 25), (10, 26), (7, 1)] {
            let day = Day::from_civil(2026, m, d);
            let start = zone.start(day);
            assert_eq!((zone.day(start), zone.hour(start)), (day, 0));
            assert_eq!(zone.day(Timestamp(start.0 - 1)), day.plus(-1));
        }
    }
    #[test]
    fn this_computer_has_a_zone() {
        let zone = Zone::local();
        let now = OffsetDateTime::now_local().unwrap();
        let at = Timestamp(now.unix_timestamp());
        assert_eq!(zone.offset(at), now.offset().whole_seconds());
        assert_eq!(zone.hour(at), usize::from(now.hour()));
    }
}
