//! `UtcTime`: a moment as milliseconds since 1970 (UTC), read from and
//! written as the API's ISO 8601 stamps (`2026-12-11T20:15:03.1234567Z`)
//! without a date library in the islands.

use std::ops::Add;
use std::ops::Sub;

/// Milliseconds since 1970-01-01T00:00:00Z, on some clock (the browser's
/// or the server's; `ClockSync` converts).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct UtcTime(pub f64);

const MS_PER_DAY: f64 = 86_400_000.0;

impl UtcTime {
    /// Reads `YYYY-MM-DDTHH:MM:SS[.fraction](Z|±HH:MM)`.
    pub fn parse(text: &str) -> Option<Self> {
        let (date, time) = text.split_once('T')?;
        let mut parts = date.splitn(3, '-');
        let year: i64 = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let (clock, offset_minutes) = split_zone(time)?;
        let mut fields = clock.splitn(3, ':');
        let hours: f64 = fields.next()?.parse().ok()?;
        let minutes: f64 = fields.next()?.parse().ok()?;
        let seconds: f64 = fields.next()?.parse().ok()?;
        #[expect(clippy::cast_precision_loss, reason = "days since 1970 fit an f64")]
        let days = days_from_civil(year, month, day) as f64;
        let millis = days * MS_PER_DAY + (hours * 3600.0 + minutes * 60.0 + seconds) * 1000.0
            - f64::from(offset_minutes) * 60_000.0;
        Some(Self(millis))
    }

    /// `YYYY-MM-DDTHH:MM:SS.mmmZ`.
    pub fn to_iso(self) -> String {
        let millis = self.0.round();
        let days = (millis / MS_PER_DAY).floor();
        let in_day = millis - days * MS_PER_DAY;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "whole days and milliseconds of a day"
        )]
        let (days, in_day) = (days as i64, in_day as i64);
        let (year, month, day) = civil_from_days(days);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
            in_day / 3_600_000,
            in_day / 60_000 % 60,
            in_day / 1000 % 60,
            in_day % 1000
        )
    }
}

impl Add<f64> for UtcTime {
    type Output = Self;

    fn add(self, millis: f64) -> Self {
        Self(self.0 + millis)
    }
}

impl Sub<f64> for UtcTime {
    type Output = Self;

    fn sub(self, millis: f64) -> Self {
        Self(self.0 - millis)
    }
}

impl Sub for UtcTime {
    /// Milliseconds between the two.
    type Output = f64;

    fn sub(self, other: Self) -> f64 {
        self.0 - other.0
    }
}

/// The clock part and the zone's offset in minutes.
fn split_zone(time: &str) -> Option<(&str, i32)> {
    if let Some(clock) = time.strip_suffix('Z') {
        return Some((clock, 0));
    }
    let at = time.rfind(['+', '-'])?;
    let (clock, zone) = time.split_at(at);
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    let (hours, minutes) = zone[1..].split_once(':')?;
    let hours: i32 = hours.parse().ok()?;
    let minutes: i32 = minutes.parse().ok()?;
    Some((clock, sign * (hours * 60 + minutes)))
}

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date of a day since 1970 (Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_stamps() {
        let time = UtcTime::parse("2026-12-11T20:15:03.1234567Z").expect("a stamp");
        assert_eq!(time.to_iso(), "2026-12-11T20:15:03.123Z");
        assert_eq!(UtcTime::parse("1970-01-01T00:00:00Z"), Some(UtcTime(0.0)));
        assert_eq!(
            UtcTime::parse("2000-03-01T00:00:00Z").map(|time| time.0),
            Some(951_868_800_000.0)
        );
        let zoned = UtcTime::parse("2026-12-11T21:15:03.123+01:00").expect("a stamp");
        assert_eq!(zoned.to_iso(), "2026-12-11T20:15:03.123Z");
        assert_eq!(
            UtcTime::parse("2026-13-01T00:00:00Z"),
            None,
            "no 13th month"
        );
        assert_eq!(UtcTime::parse("yesterday"), None, "not a stamp");
    }
}
