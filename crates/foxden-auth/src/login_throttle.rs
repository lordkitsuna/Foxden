//! `LoginThrottle`: growing delays after failed logins from one client
//! address (M1 review, C). Jellyfin has no rate limit; its only defence is
//! the per-user lockout, which anyone can trigger.
//!
//! A password check in progress counts as a failure until it ends
//! ([`LoginThrottle::begin`]), so many at once from one address wait like
//! failures one after another. IPv6 addresses count by their /64, which
//! one host usually holds whole.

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
    /// Password checks begun and not yet ended.
    pending: u32,
    last: DateTime<Utc>,
}

impl Failures {
    /// When the next attempt is allowed: three free failures, then 1, 2,
    /// 4 ... seconds after the last one, at most a minute.
    fn next_allowed(self) -> DateTime<Utc> {
        let count = self.count.saturating_add(self.pending);
        if count < FREE_FAILURES {
            return self.last;
        }
        let exponent = (count - FREE_FAILURES).min(6);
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
        let Some(failures) = self.lock().get(&key(address)).copied() else {
            return Ok(());
        };
        wait(failures, now)
    }

    /// Like [`Self::check`], and when allowed, a password check begins:
    /// it counts as a failure until [`Self::record_failure`],
    /// [`Self::record_success`] or [`Self::release`] ends it.
    ///
    /// # Errors
    /// It must wait; the error says how long.
    pub fn begin(&self, address: IpAddr, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        let mut failures = self.lock();
        let entry = entry(&mut failures, key(address), now);
        wait(*entry, now)?;
        entry.pending = entry.pending.saturating_add(1);
        entry.last = now;
        Ok(())
    }

    /// A wrong user name or password from `address` (ending a check
    /// begun, if any).
    pub fn record_failure(&self, address: IpAddr, now: DateTime<Utc>) {
        let mut failures = self.lock();
        let entry = entry(&mut failures, key(address), now);
        entry.pending = entry.pending.saturating_sub(1);
        entry.count = entry.count.saturating_add(1);
        entry.last = now;
    }

    /// A successful login from `address` ends its check. The address's
    /// failures stay until they are forgotten: clearing them would let
    /// one account's logins reset guessing at another's (and end the
    /// other checks running from it).
    pub fn record_success(&self, address: IpAddr) {
        self.release(address);
    }

    /// A check begun from `address` ended without a verdict on the
    /// password (a disabled user, a failing database).
    pub fn release(&self, address: IpAddr) {
        if let Some(entry) = self.lock().get_mut(&key(address)) {
            entry.pending = entry.pending.saturating_sub(1);
        }
    }
}

/// The entry of `key`, made or restarted when forgotten (pruning the
/// forgotten ones when there are many).
fn entry(
    failures: &mut HashMap<IpAddr, Failures>,
    key: IpAddr,
    now: DateTime<Utc>,
) -> &mut Failures {
    if failures.len() > PRUNE_ABOVE {
        failures.retain(|_, entry| !entry.forgotten(now) || entry.pending > 0);
    }
    let entry = failures.entry(key).or_insert(Failures {
        count: 0,
        pending: 0,
        last: now,
    });
    if entry.forgotten(now) {
        *entry = Failures {
            count: 0,
            pending: 0,
            last: now,
        };
    }
    entry
}

/// `Ok` when `failures` allow an attempt at `now`, else the wait.
fn wait(failures: Failures, now: DateTime<Utc>) -> Result<(), RetryAfter> {
    let allowed = failures.next_allowed();
    if failures.forgotten(now) || now >= allowed {
        return Ok(());
    }
    let wait = allowed - now;
    Err(RetryAfter {
        seconds: (wait.num_milliseconds() + 999) / 1000,
    })
}

/// The address failures count under: IPv4 as it is, IPv6 by its /64.
fn key(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => {
            let network = u128::from(address) & !u128::from(u64::MAX);
            IpAddr::V6(network.into())
        }
        v4 @ IpAddr::V4(_) => v4,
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
    fn a_success_leaves_the_failures_and_time_clears_them() {
        let throttle = LoginThrottle::new();
        let start = Utc::now();
        // Guesses at one account, a login to another between them.
        for _ in 0..2 {
            assert_eq!(throttle.begin(address(), start), Ok(()));
            throttle.record_failure(address(), start);
        }
        assert_eq!(throttle.begin(address(), start), Ok(()));
        throttle.record_success(address());
        assert_eq!(throttle.begin(address(), start), Ok(()));
        throttle.record_failure(address(), start);
        assert_eq!(
            throttle.check(address(), start),
            Err(RetryAfter { seconds: 1 }),
            "the success did not reset the count"
        );
        let later = start + Duration::seconds(1);
        assert_eq!(throttle.begin(address(), later), Ok(()));
        throttle.record_success(address());
        assert_eq!(
            throttle.check(address(), later),
            Err(RetryAfter { seconds: 1 }),
            "still three failures"
        );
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

    #[test]
    fn checks_in_progress_count() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        for _ in 0..3 {
            assert_eq!(throttle.begin(address(), now), Ok(()), "free attempts");
        }
        assert_eq!(
            throttle.begin(address(), now),
            Err(RetryAfter { seconds: 1 }),
            "a fourth at the same time waits"
        );
        throttle.release(address());
        throttle.release(address());
        throttle.release(address());
        assert_eq!(throttle.begin(address(), now), Ok(()), "ended checks free");
    }

    #[test]
    fn ipv6_counts_by_its_64() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        let one: IpAddr = "2001:db8:1:2::1".parse().expect("an address");
        let other: IpAddr = "2001:db8:1:2:ffff::9".parse().expect("an address");
        let elsewhere: IpAddr = "2001:db8:1:3::1".parse().expect("an address");
        for _ in 0..3 {
            throttle.record_failure(one, now);
        }
        assert!(throttle.check(other, now).is_err(), "the same /64");
        assert_eq!(throttle.check(elsewhere, now), Ok(()), "another /64");
    }
}
