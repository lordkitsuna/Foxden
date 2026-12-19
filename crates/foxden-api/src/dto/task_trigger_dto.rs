//! A `TaskTriggerInfo` DTO read as the domain's `TaskTrigger`
//! (`ScheduledTaskWorker.GetTrigger`), and the ticks default triggers
//! are written in.

use chrono::TimeDelta;
use chrono::Weekday;
use foxden_core::TaskTrigger;
use foxden_model::generated::enums::DayOfWeek;
use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;

/// 100 ns ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;

/// `GetTrigger`: the trigger `info` describes; the message of Jellyfin's
/// `ArgumentException` when a value it needs is missing.
///
/// # Errors
/// A daily or weekly trigger without `TimeOfDayTicks`, a weekly one
/// without `DayOfWeek`, an interval one without `IntervalTicks`.
pub fn from_info(info: &TaskTriggerInfo) -> Result<TaskTrigger, String> {
    let time_of_day = || {
        info.time_of_day_ticks
            .map(ticks)
            .ok_or_else(|| "Info did not contain a TimeOfDayTicks. (Parameter 'info')".to_owned())
    };
    match info.r#type {
        TaskTriggerInfoType::DailyTrigger => Ok(TaskTrigger::Daily {
            time_of_day: time_of_day()?,
        }),
        TaskTriggerInfoType::WeeklyTrigger => {
            let time_of_day = time_of_day()?;
            let day = info
                .day_of_week
                .map(weekday)
                .ok_or_else(|| "Info did not contain a DayOfWeek. (Parameter 'info')".to_owned())?;
            Ok(TaskTrigger::Weekly { day, time_of_day })
        }
        TaskTriggerInfoType::IntervalTrigger => {
            let interval = info.interval_ticks.map(ticks).ok_or_else(|| {
                "Info did not contain a IntervalTicks. (Parameter 'info')".to_owned()
            })?;
            Ok(TaskTrigger::Interval { interval })
        }
        TaskTriggerInfoType::StartupTrigger => Ok(TaskTrigger::Startup),
    }
}

fn ticks(value: i64) -> TimeDelta {
    TimeDelta::microseconds(value / 10)
}

fn weekday(day: DayOfWeek) -> Weekday {
    match day {
        DayOfWeek::Sunday => Weekday::Sun,
        DayOfWeek::Monday => Weekday::Mon,
        DayOfWeek::Tuesday => Weekday::Tue,
        DayOfWeek::Wednesday => Weekday::Wed,
        DayOfWeek::Thursday => Weekday::Thu,
        DayOfWeek::Friday => Weekday::Fri,
        DayOfWeek::Saturday => Weekday::Sat,
    }
}

/// `TimeOfDayTicks` of a time, for default triggers.
#[must_use]
pub const fn time_of_day_ticks(hours: i64) -> i64 {
    hours * 3600 * TICKS_PER_SECOND
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_need_their_values() {
        let info = TaskTriggerInfo {
            r#type: TaskTriggerInfoType::DailyTrigger,
            ..TaskTriggerInfo::default()
        };
        assert!(from_info(&info).is_err());
        let info = TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(time_of_day_ticks(12)),
            ..TaskTriggerInfo::default()
        };
        assert_eq!(
            from_info(&info),
            Ok(TaskTrigger::Interval {
                interval: TimeDelta::hours(12)
            })
        );
    }
}
