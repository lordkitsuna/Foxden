//! Jellyfin's time unit, the .NET tick (100 ns): positions and run times
//! on the wire are counted in it.

/// Ticks in a second.
pub const PER_SECOND: i64 = 10_000_000;
/// Ticks in a minute.
pub const PER_MINUTE: i64 = 60 * PER_SECOND;

/// `ticks` in seconds.
#[must_use]
pub fn to_seconds(ticks: i64) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "positions and run times are far below 2^52 ticks"
    )]
    let ticks = ticks as f64;
    ticks / 10_000_000.0
}

/// `seconds` in ticks, to the nearest one.
#[must_use]
pub fn from_seconds(seconds: f64) -> i64 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "positions are far below 2^63 ticks"
    )]
    let ticks = (seconds * 10_000_000.0).round() as i64;
    ticks
}

/// jellyfin-web's `getDisplayRunningTime`: `m:ss`, or `h:mm:ss` from an
/// hour ("4:05", "1:02:03").
#[cfg(feature = "ssr")]
#[must_use]
pub fn running_time(ticks: i64) -> String {
    let total = ticks / PER_SECOND;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_and_ticks() {
        assert!((to_seconds(25_000_000) - 2.5).abs() < f64::EPSILON);
        assert_eq!(from_seconds(2.5), 25_000_000);
        assert_eq!(from_seconds(0.123_456_789_9), 1_234_568, "rounded");
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn running_times() {
        assert_eq!(running_time(65 * PER_SECOND), "1:05");
        assert_eq!(running_time(245 * PER_SECOND), "4:05");
        assert_eq!(running_time(3723 * PER_SECOND), "1:02:03");
    }
}
