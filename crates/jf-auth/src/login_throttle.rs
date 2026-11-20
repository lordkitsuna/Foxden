//! `LoginThrottle`: growing delays after failed logins from one client
//! address (M1 review, C). Jellyfin has no rate limit; its only defence is
//! the per-user lockout, which anyone can trigger.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;

/// Failures allowed without any wait.
const FREE_FAILURES: u32 = 3;
/// The longest wait between attempts.
const MAX_DELAY_SECONDS: i64 = 60;
/// An address's failures are forgotten this long after the last one.
const FORGET_AFTER_MINUTES: i64 = 15;
/// Above this many tracked addresses, forgotten ones are pruned.
const PRUNE_ABOVE: usize = 10_000;

/// One address's recent failures.
#[derive(Debug, Clone, Copy)]
struct Failures {
    count: u32,
    last: DateTime<Utc>,
}

impl Failures {
    /// When the next attempt is allowed: three free failures, then 1, 2,
    /// 4 ... seconds after the last one, at most a minute.
    fn next_allowed(self) -> DateTime<Utc> {
        if self.count < FREE_FAILURES {
            return self.last;
        }
        let exponent = (self.count - FREE_FAILURES).min(6);
        let seconds = (1_i64 << exponent).min(MAX_DELAY_SECONDS);
        self.last + Duration::seconds(seconds)
    }

    fn forgotten(self, now: DateTime<Utc>) -> bool {
        now - self.last > Duration::minutes(FORGET_AFTER_MINUTES)
    }
}

/// A refused attempt: how long until the next one is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryAfter {
    pub seconds: i64,
}

/// Failed logins per client address, in memory.
#[derive(Debug, Default)]
pub struct LoginThrottle {
    failures: Mutex<HashMap<IpAddr, Failures>>,
}

impl LoginThrottle {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<IpAddr, Failures>> {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `address` may try now.
    ///
    /// # Errors
    /// It must wait; the error says how long.
    pub fn check(&self, address: IpAddr, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        let Some(failures) = self.lock().get(&address).copied() else {
            return Ok(());
        };
        let allowed = failures.next_allowed();
        if failures.forgotten(now) || now >= allowed {
            return Ok(());
        }
        let wait = allowed - now;
        Err(RetryAfter {
            seconds: (wait.num_milliseconds() + 999) / 1000,
        })
    }

    /// A wrong user name or password from `address`.
    pub fn record_failure(&self, address: IpAddr, now: DateTime<Utc>) {
        let mut failures = self.lock();
        if failures.len() > PRUNE_ABOVE {
            failures.retain(|_, entry| !entry.forgotten(now));
        }
        let entry = failures.entry(address).or_insert(Failures {
            count: 0,
            last: now,
        });
        if entry.forgotten(now) {
            entry.count = 0;
        }
        entry.count = entry.count.saturating_add(1);
        entry.last = now;
    }

    /// A successful login from `address` clears its failures.
    pub fn record_success(&self, address: IpAddr) {
        self.lock().remove(&address);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address() -> IpAddr {
        IpAddr::from([203, 0, 113, 7])
    }

    #[test]
    fn three_free_failures_then_growing_waits() {
        let throttle = LoginThrottle::new();
        let start = Utc::now();
        for _ in 0..3 {
            assert_eq!(throttle.check(address(), start), Ok(()));
            throttle.record_failure(address(), start);
        }
        assert_eq!(
            throttle.check(address(), start),
            Err(RetryAfter { seconds: 1 })
        );
        let later = start + Duration::seconds(1);
        assert_eq!(throttle.check(address(), later), Ok(()));
        throttle.record_failure(address(), later);
        assert_eq!(
            throttle.check(address(), later),
            Err(RetryAfter { seconds: 2 })
        );
        for _ in 0..20 {
            throttle.record_failure(address(), later);
        }
        assert_eq!(
            throttle.check(address(), later),
            Err(RetryAfter { seconds: 60 }),
            "capped at a minute"
        );
        assert_eq!(
            throttle.check(IpAddr::from([198, 51, 100, 1]), later),
            Ok(()),
            "per address"
        );
    }

    #[test]
    fn success_and_time_clear_failures() {
        let throttle = LoginThrottle::new();
        let start = Utc::now();
        for _ in 0..5 {
            throttle.record_failure(address(), start);
        }
        throttle.record_success(address());
        assert_eq!(throttle.check(address(), start), Ok(()));
        for _ in 0..5 {
            throttle.record_failure(address(), start);
        }
        let much_later = start + Duration::minutes(16);
        assert_eq!(throttle.check(address(), much_later), Ok(()));
        throttle.record_failure(address(), much_later);
        assert_eq!(
            throttle.check(address(), much_later),
            Ok(()),
            "the count started over"
        );
    }
}
