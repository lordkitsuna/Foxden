//! Jellyfin's time unit, the .NET tick (100 ns): positions, run times and
//! offsets on the wire and in the database are counted in it.

/// Ticks in a millisecond.
pub const PER_MILLISECOND: i64 = 10_000;
/// Ticks in a second.
pub const PER_SECOND: i64 = 10_000_000;
/// Ticks in a minute.
pub const PER_MINUTE: i64 = 60 * PER_SECOND;

/// `ticks` in seconds.
#[must_use]
pub fn to_seconds(ticks: i64) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "media times are far below 2^52 ticks (14 years)"
    )]
    let ticks = ticks as f64;
    ticks / 10_000_000.0
}

/// `seconds` in ticks, to the nearest one (saturating past the range).
#[must_use]
pub fn from_seconds(seconds: f64) -> i64 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a float to integer cast saturates"
    )]
    let ticks = (seconds * 10_000_000.0).round() as i64;
    ticks
}

#[cfg(test)]
mod tests {
    #[test]
    fn seconds_round_trip() {
        assert!((super::to_seconds(15_000_000) - 1.5).abs() < f64::EPSILON);
        assert_eq!(super::from_seconds(1.5), 15_000_000);
        assert_eq!(super::from_seconds(0.000_000_04), 0, "to the nearest tick");
        assert_eq!(super::from_seconds(f64::MAX), i64::MAX);
        assert_eq!(super::PER_MINUTE, 600_000_000);
    }
}
