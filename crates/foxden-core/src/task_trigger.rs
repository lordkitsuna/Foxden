//! `TaskTrigger`: when a scheduled task runs (Jellyfin's `DailyTrigger`,
//! `WeeklyTrigger`, `IntervalTrigger`, `StartupTrigger`). Daily and weekly
//! times are the server's local time.

use chrono::DateTime;
use chrono::Datelike;
use chrono::Days;
use chrono::Local;
use chrono::NaiveTime;
use chrono::TimeDelta;
use chrono::Utc;
use chrono::Weekday;

/// A trigger, checked (`GetTrigger`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskTrigger {
    Daily {
        time_of_day: TimeDelta,
    },
    Weekly {
        day: Weekday,
        time_of_day: TimeDelta,
    },
    Interval {
        interval: TimeDelta,
    },
    /// Three seconds after the server starts.
    Startup,
}

impl TaskTrigger {
    /// How long from `now` until the trigger fires; none for a startup
    /// trigger after startup. `last_end` is the task's last result's end,
    /// `last_start` when this trigger last fired.
    #[must_use]
    pub fn due_in(
        self,
        now: DateTime<Local>,
        last_end: Option<DateTime<Utc>>,
        last_start: Option<DateTime<Utc>>,
        at_startup: bool,
    ) -> Option<TimeDelta> {
        match self {
            Self::Daily { time_of_day } => Some(next_daily(now, time_of_day) - now),
            Self::Weekly { day, time_of_day } => Some(next_weekly(now, day, time_of_day) - now),
            Self::Interval { interval } => Some(interval_due(
                now.with_timezone(&Utc),
                last_end,
                last_start,
                interval,
            )),
            Self::Startup => at_startup.then(|| TimeDelta::seconds(3)),
        }
    }
}

/// Local midnight of `now`'s date plus `days` and `time_of_day`.
fn at(now: DateTime<Local>, days: u64, time_of_day: TimeDelta) -> DateTime<Local> {
    let date = now.date_naive() + Days::new(days);
    let midnight = date.and_time(NaiveTime::MIN);
    let naive = midnight + time_of_day;
    naive
        .and_local_timezone(Local)
        .earliest()
        .unwrap_or_else(|| now + TimeDelta::days(1))
}

/// `DailyTrigger.Start`: today at the time, or tomorrow once it passed.
fn next_daily(now: DateTime<Local>, time_of_day: TimeDelta) -> DateTime<Local> {
    let since_midnight = now - at(now, 0, TimeDelta::zero());
    let days = u64::from(since_midnight > time_of_day);
    at(now, days, time_of_day)
}

/// `WeeklyTrigger.GetNextTriggerDateTime`: on the day, later today or a
/// week on; otherwise the next such day.
fn next_weekly(now: DateTime<Local>, day: Weekday, time_of_day: TimeDelta) -> DateTime<Local> {
    let today = now.weekday();
    if today == day {
        let since_midnight = now - at(now, 0, TimeDelta::zero());
        let days = if since_midnight < time_of_day { 0 } else { 7 };
        return at(now, days, time_of_day);
    }
    let ahead = (7 + day.num_days_from_sunday() - today.num_days_from_sunday()) % 7;
    at(now, u64::from(ahead), time_of_day)
}

/// `IntervalTrigger.Start`: an hour from now for a task never run, else
/// the interval after the latest of its last end, this trigger's last
/// start and a minute from now; at most 7 days.
fn interval_due(
    now: DateTime<Utc>,
    last_end: Option<DateTime<Utc>>,
    last_start: Option<DateTime<Utc>>,
    interval: TimeDelta,
) -> TimeDelta {
    let fire = match last_end {
        None => now + TimeDelta::hours(1),
        Some(end) => {
            let soonest = now + TimeDelta::minutes(1);
            let base = [Some(end), last_start, Some(soonest)]
                .into_iter()
                .flatten()
                .max()
                .unwrap_or(soonest);
            base + interval
        }
    };
    (fire - now).min(TimeDelta::days(7))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn local(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 12, day, hour, minute, 0)
            .earliest()
            .expect("a local time")
    }

    #[test]
    fn daily_and_weekly_times() {
        let three = TimeDelta::hours(3);
        // 2026-12-07 is a Monday.
        let now = local(7, 2, 0);
        assert_eq!(next_daily(now, three), local(7, 3, 0), "later today");
        assert_eq!(
            next_daily(local(7, 4, 0), three),
            local(8, 3, 0),
            "tomorrow"
        );
        assert_eq!(next_weekly(now, Weekday::Mon, three), local(7, 3, 0));
        assert_eq!(
            next_weekly(local(7, 4, 0), Weekday::Mon, three),
            local(14, 3, 0),
            "a week on"
        );
        assert_eq!(next_weekly(now, Weekday::Wed, three), local(9, 3, 0));
        assert_eq!(next_weekly(now, Weekday::Sun, three), local(13, 3, 0));
    }

    #[test]
    fn intervals_follow_the_last_run() {
        let now = Utc::now();
        let twelve = TimeDelta::hours(12);
        assert_eq!(
            interval_due(now, None, None, twelve),
            TimeDelta::hours(1),
            "never run"
        );
        let ended = now - TimeDelta::hours(2);
        assert_eq!(
            interval_due(now, Some(ended), None, twelve),
            TimeDelta::minutes(1) + twelve,
            "a minute from now at least"
        );
        let recent = now + TimeDelta::hours(1);
        assert_eq!(
            interval_due(now, Some(recent), None, twelve),
            TimeDelta::hours(13)
        );
        assert_eq!(
            interval_due(now, Some(now), None, TimeDelta::days(30)),
            TimeDelta::days(7),
            "capped"
        );
    }
}
