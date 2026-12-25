//! `WrongPins`: the wrong password-reset PINs tried lately, from anyone
//! (outside review, 2026-12-24). The login throttle holds back one
//! address; at [`MAX_WRONG_PINS`] wrong PINs within a PIN's lifetime the
//! resets under way are cancelled, so guesses spread over many addresses
//! never add up (Jellyfin has no limit).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;

/// Wrong PINs within [`WINDOW`] that cancel the resets under way.
pub const MAX_WRONG_PINS: usize = 100;
/// How long a wrong PIN counts: a PIN's lifetime.
const WINDOW: TimeDelta = TimeDelta::minutes(30);

/// When the wrong PINs of the last [`WINDOW`] were tried, oldest first.
#[derive(Debug, Default)]
pub struct WrongPins {
    tried: Mutex<VecDeque<DateTime<Utc>>>,
}

impl WrongPins {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts a wrong PIN tried at `now`; `true` when that makes
    /// [`MAX_WRONG_PINS`], and the count starts again.
    pub fn record(&self, now: DateTime<Utc>) -> bool {
        let mut tried = self.tried.lock().unwrap_or_else(PoisonError::into_inner);
        while tried.front().is_some_and(|&at| now - at >= WINDOW) {
            tried.pop_front();
        }
        tried.push_back(now);
        if tried.len() < MAX_WRONG_PINS {
            return false;
        }
        tried.clear();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_wrong_pins_within_a_pins_lifetime_add_up() {
        let pins = WrongPins::new();
        let start = Utc::now();
        for index in 1..MAX_WRONG_PINS {
            let at = start + TimeDelta::seconds(i64::try_from(index).expect("small"));
            assert!(!pins.record(at));
        }
        assert!(pins.record(start + TimeDelta::minutes(10)), "the limit");
        assert!(
            !pins.record(start + TimeDelta::minutes(11)),
            "counted again from none"
        );
        let pins = WrongPins::new();
        for index in 0..MAX_WRONG_PINS {
            let minutes = i64::try_from(index).expect("small");
            assert!(
                !pins.record(start + TimeDelta::minutes(minutes)),
                "spread out"
            );
        }
    }
}
