//! Hours of the day the operator chose: the quiet hours of the push devices
//! ([`super::push`]) and those in which the ideas in line start
//! ([`super::idea_queue`]). They are the same every day, on the clock of one time
//! zone, summer time included, and may go over midnight.
//!
//! Nothing here reads a clock or a file: the moment is given.

use std::ops::Range;

use jiff::civil::{Date, Time};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Span, Timestamp};

const DAY_MINUTES: u16 = 24 * 60;
const STEP_MINUTES: u16 = 15;

/// What is wrong with these two times.
pub(super) fn check(from: u16, to: u16) -> Result<(), &'static str> {
    let ok = |minutes: u16| minutes < DAY_MINUTES && minutes.is_multiple_of(STEP_MINUTES);
    if !ok(from) || !ok(to) {
        return Err("`from` and `to` are minutes after midnight, in steps of 15, below 1440");
    }
    if from == to {
        return Err("`from` and `to` must differ");
    }
    Ok(())
}

/// The name as it is kept, when this daemon knows the zone.
pub(super) fn known_zone(name: Option<String>) -> Option<String> {
    name.filter(|n| TimeZone::get(n).is_ok())
}

/// From one time of day to another, on the clock of `zone`.
pub(super) struct Hours {
    zone: TimeZone,
    from: u16,
    to: u16,
}

impl Hours {
    /// `from` and `to` are minutes after midnight. Without a zone, or with one
    /// that is not known here, the daemon's own clock counts.
    pub(super) fn of(zone: Option<&str>, from: u16, to: u16) -> Self {
        let zone = zone.and_then(|z| TimeZone::get(z).ok());
        Self {
            zone: zone.unwrap_or_else(TimeZone::system),
            from,
            to,
        }
    }

    /// The first moment at which the clock shows this time or, when it skips it,
    /// the end of the gap.
    fn first_at(&self, day: Date, minutes: u16) -> Option<i64> {
        let (hour, minute) = (minutes / 60, minutes % 60);
        let time = Time::new(hour.try_into().ok()?, minute.try_into().ok()?, 0, 0).ok()?;
        let mut at = day.to_datetime(time);
        // A zone that moved across the date line skipped a whole day.
        for _ in 0..=2 * DAY_MINUTES / STEP_MINUTES {
            let shown = self.zone.to_ambiguous_timestamp(at);
            if !matches!(shown.offset(), AmbiguousOffset::Gap { .. }) {
                return Some(shown.earlier().ok()?.as_second());
            }
            at = at.checked_add(Span::new().minutes(STEP_MINUTES)).ok()?;
        }
        None
    }

    /// The hours that begin on `day`. They are a span between two moments, not a
    /// look at the clock: the hour that comes twice in autumn begins no second one.
    fn on(&self, day: Date) -> Option<Range<i64>> {
        let last = if self.from < self.to {
            day
        } else {
            day.tomorrow().ok()?
        };
        Some(self.first_at(day, self.from)?..self.first_at(last, self.to)?)
    }

    fn day_of(&self, unix: i64) -> Option<Date> {
        let at = Timestamp::from_second(unix).ok()?;
        Some(self.zone.to_datetime(at).date())
    }

    /// The end of the hours `now` lies in; `None` outside them.
    pub(super) fn end(&self, now_unix: i64) -> Option<i64> {
        let today = self.day_of(now_unix)?;
        [today.yesterday().ok()?, today]
            .into_iter()
            .filter_map(|day| self.on(day))
            .find(|hours| hours.contains(&now_unix))
            .map(|hours| hours.end)
    }

    /// When they begin next, after `now`.
    pub(super) fn next_start(&self, now_unix: i64) -> Option<i64> {
        let mut day = self.day_of(now_unix)?;
        // On the day the clock goes on, short hours can fall into the gap.
        for _ in 0..=3 {
            let hours = self.on(day).filter(|h| !h.is_empty());
            if let Some(hours) = hours.filter(|h| h.start > now_unix) {
                return Some(hours.start);
            }
            day = day.tomorrow().ok()?;
        }
        None
    }

    /// What the clock shows at `unix`: `07:30`.
    pub(super) fn clock(&self, unix: i64) -> Option<String> {
        let at = Timestamp::from_second(unix).ok()?;
        let time = self.zone.to_datetime(at).time();
        Some(format!("{:02}:{:02}", time.hour(), time.minute()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rfc3339: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .timestamp()
    }

    fn in_rome(from: u16, to: u16) -> Hours {
        Hours::of(Some("Europe/Rome"), from, to)
    }

    #[test]
    fn they_begin_next_today_or_tomorrow() {
        let night = in_rome(23 * 60, 7 * 60);
        for (now, next) in [
            ("2026-12-25T07:00:00+01:00", "2026-12-25T23:00:00+01:00"),
            ("2026-12-25T22:59:59+01:00", "2026-12-25T23:00:00+01:00"),
            ("2026-12-25T23:00:00+01:00", "2026-12-26T23:00:00+01:00"),
            ("2026-12-26T03:00:00+01:00", "2026-12-26T23:00:00+01:00"),
            // The day has 23 hours, and 25.
            ("2026-03-29T00:30:00+01:00", "2026-03-29T23:00:00+02:00"),
            ("2026-10-25T00:30:00+02:00", "2026-10-25T23:00:00+01:00"),
        ] {
            assert_eq!(night.next_start(at(now)), Some(at(next)), "{now}");
        }
        assert_eq!(
            night.clock(at("2026-12-25T22:00:00Z")).as_deref(),
            Some("23:00")
        );
    }

    #[test]
    fn a_start_the_clock_skips_or_shows_twice_is_one_moment() {
        let hours = in_rome(2 * 60 + 30, 5 * 60);
        let skipped = at("2026-03-29T03:00:00+02:00");
        assert_eq!(hours.next_start(skipped - 1), Some(skipped));
        assert!(hours.end(skipped - 1).is_none() && hours.end(skipped).is_some());

        let first = at("2026-10-25T02:30:00+02:00");
        assert_eq!(hours.next_start(first - 1), Some(first));
        // The clock shows 02:15 again: they have begun.
        assert!(hours.end(at("2026-10-25T02:15:00+01:00")).is_some());

        // All of them fall into the gap: they are left out that day.
        let short = in_rome(2 * 60, 3 * 60);
        assert_eq!(
            short.next_start(skipped - 1),
            Some(at("2026-03-30T02:00:00+02:00"))
        );
    }

    #[test]
    fn times_that_are_none_have_no_moment() {
        for (from, to) in [(1500, 60), (60, 1500)] {
            assert_eq!(in_rome(from, to).end(0), None);
            assert_eq!(in_rome(from, to).next_start(0), None);
        }
    }
}
