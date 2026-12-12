//! `Ticks`: a media position or length in .NET ticks (100 ns), as
//! Jellyfin's wire format counts them.

use std::ops::Add;
use std::ops::Sub;

use chrono::TimeDelta;

/// Ticks in a millisecond.
const PER_MILLISECOND: i64 = 10_000;

/// A position or length in 100 ns ticks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticks(i64);

impl Ticks {
    pub const ZERO: Self = Self(0);

    #[must_use]
    pub const fn new(ticks: i64) -> Self {
        Self(ticks)
    }

    /// The ticks a stretch of wall-clock time plays.
    #[must_use]
    pub fn from_time_delta(delta: TimeDelta) -> Self {
        let micros = delta
            .num_microseconds()
            .unwrap_or(if delta < TimeDelta::zero() {
                i64::MIN / 10
            } else {
                i64::MAX / 10
            });
        Self(micros.saturating_mul(10))
    }

    #[must_use]
    pub const fn from_millis(millis: i64) -> Self {
        Self(millis.saturating_mul(PER_MILLISECOND))
    }

    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    /// The wall-clock time this many ticks take to play.
    #[must_use]
    pub fn to_time_delta(self) -> TimeDelta {
        TimeDelta::microseconds(self.0 / 10)
    }

    #[must_use]
    pub fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }
}

impl Add for Ticks {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }
}

impl Sub for Ticks {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_and_ticks_convert_both_ways() {
        let delta = TimeDelta::milliseconds(1500);
        assert_eq!(Ticks::from_time_delta(delta), Ticks::new(15_000_000));
        assert_eq!(Ticks::new(15_000_000).to_time_delta(), delta);
        assert_eq!(Ticks::from_millis(2), Ticks::new(20_000));
    }
}
