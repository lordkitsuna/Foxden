//! `Playback`: what the group as a whole does, and `Clock`, where the
//! playing group is at any time.

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;

use crate::GroupState;
use crate::Ticks;

/// The group's playback (its `GroupStateType` and position).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Playback {
    Idle {
        position: Ticks,
    },
    /// Members load an item or a position; the group goes on when all
    /// are ready or at the deadline.
    Waiting(Waiting),
    Paused {
        position: Ticks,
    },
    Playing(Clock),
}

/// A wait for members to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waiting {
    pub position: Ticks,
    /// Play when done (else pause).
    pub resume: bool,
    pub deadline: DateTime<Utc>,
}

/// The playing group's clock: at `at` it is at `position` (`at` may lie
/// ahead: the moment playback starts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub position: Ticks,
    pub at: DateTime<Utc>,
}

impl Clock {
    /// Where the group is at `time`.
    #[must_use]
    pub fn position_at(&self, time: DateTime<Utc>) -> Ticks {
        let elapsed = (time - self.at).max(TimeDelta::zero());
        self.position + Ticks::from_time_delta(elapsed)
    }

    /// When the group is (or was) at `position`.
    #[must_use]
    pub fn time_at(&self, position: Ticks) -> DateTime<Utc> {
        self.at + (position - self.position).to_time_delta()
    }
}

impl Playback {
    #[must_use]
    pub const fn state(&self) -> GroupState {
        match self {
            Self::Idle { .. } => GroupState::Idle,
            Self::Waiting(_) => GroupState::Waiting,
            Self::Paused { .. } => GroupState::Paused,
            Self::Playing(_) => GroupState::Playing,
        }
    }

    /// The group's position at `now`.
    #[must_use]
    pub fn position_at(&self, now: DateTime<Utc>) -> Ticks {
        match self {
            Self::Idle { position } | Self::Paused { position } => *position,
            Self::Waiting(waiting) => waiting.position,
            Self::Playing(clock) => clock.position_at(now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_counts_from_its_start() {
        let start = DateTime::from_timestamp(1_000, 0).expect("a valid time");
        let clock = Clock {
            position: Ticks::from_millis(10_000),
            at: start,
        };
        let before = start - TimeDelta::seconds(1);
        assert_eq!(clock.position_at(before), clock.position, "not started yet");
        let later = start + TimeDelta::milliseconds(2500);
        assert_eq!(clock.position_at(later), Ticks::from_millis(12_500));
        assert_eq!(clock.time_at(Ticks::from_millis(12_500)), later);
    }
}
