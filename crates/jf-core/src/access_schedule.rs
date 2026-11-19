//! `AccessSchedule`: when a user may use the server (parental control).

use chrono::Datelike;
use chrono::NaiveDateTime;
use chrono::Timelike;
use chrono::Weekday;

use crate::name_enum::name_enum;

name_enum! {
    /// A day or group of days (Jellyfin `DynamicDayOfWeek`).
    pub enum DynamicDayOfWeek {
        Sunday,
        Monday,
        Tuesday,
        Wednesday,
        Thursday,
        Friday,
        Saturday,
        Everyday,
        Weekday,
        Weekend,
    }
}

impl DynamicDayOfWeek {
    /// Jellyfin `DayOfWeekHelper.Contains`.
    #[must_use]
    pub const fn contains(self, day: Weekday) -> bool {
        match self {
            Self::Everyday => true,
            Self::Weekday => !matches!(day, Weekday::Sat | Weekday::Sun),
            Self::Weekend => matches!(day, Weekday::Sat | Weekday::Sun),
            Self::Sunday => matches!(day, Weekday::Sun),
            Self::Monday => matches!(day, Weekday::Mon),
            Self::Tuesday => matches!(day, Weekday::Tue),
            Self::Wednesday => matches!(day, Weekday::Wed),
            Self::Thursday => matches!(day, Weekday::Thu),
            Self::Friday => matches!(day, Weekday::Fri),
            Self::Saturday => matches!(day, Weekday::Sat),
        }
    }
}

/// An allowed time window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccessSchedule {
    pub day_of_week: DynamicDayOfWeek,
    /// Hours since midnight, 0 to 24, inclusive bounds.
    pub start_hour: f64,
    pub end_hour: f64,
}

impl AccessSchedule {
    /// Jellyfin `IsParentalScheduleAllowed(schedule, date)` with the server's
    /// local time.
    #[must_use]
    pub fn allows(&self, local: NaiveDateTime) -> bool {
        let time = local.time();
        let hour = f64::from(time.num_seconds_from_midnight()) / 3600.0
            + f64::from(time.nanosecond()) / 3_600_000_000_000.0;
        self.day_of_week.contains(local.weekday())
            && hour >= self.start_hour
            && hour <= self.end_hour
    }

    /// Jellyfin `User.IsParentalScheduleAllowed`: no schedules, or any
    /// schedule allows `local`.
    #[must_use]
    pub fn any_allows(schedules: &[Self], local: NaiveDateTime) -> bool {
        schedules.is_empty() || schedules.iter().any(|schedule| schedule.allows(local))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn day_groups() {
        assert!(DynamicDayOfWeek::Weekday.contains(Weekday::Fri));
        assert!(!DynamicDayOfWeek::Weekday.contains(Weekday::Sun));
        assert!(DynamicDayOfWeek::Weekend.contains(Weekday::Sat));
        assert!(DynamicDayOfWeek::Monday.contains(Weekday::Mon));
    }

    #[test]
    fn windows_include_their_bounds() {
        let evenings = AccessSchedule {
            day_of_week: DynamicDayOfWeek::Weekday,
            start_hour: 17.0,
            end_hour: 20.5,
        };
        // 2026-11-19 is a Thursday.
        assert!(evenings.allows(at("2026-11-19 17:00")));
        assert!(evenings.allows(at("2026-11-19 20:30")));
        assert!(!evenings.allows(at("2026-11-19 20:31")));
        assert!(!evenings.allows(at("2026-11-21 18:00")), "Saturday");
        assert!(AccessSchedule::any_allows(&[], at("2026-11-21 03:00")));
        assert!(!AccessSchedule::any_allows(
            &[evenings],
            at("2026-11-21 03:00")
        ));
    }
}
