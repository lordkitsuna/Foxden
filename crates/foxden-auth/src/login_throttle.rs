//! `LoginThrottle`: growing delays after failed logins from one client
//! address (M1 review, C), and, more gently, at one account. Jellyfin has
//! no rate limit; its only defence is the per-user lockout, which anyone
//! can trigger.
//!
//! A password check in progress counts as a failure until it ends
//! ([`LoginThrottle::begin`]), so many at once from one address wait like
//! failures one after another. IPv6 addresses count by their /64, which
//! one host usually holds whole.
//!
//! An account's failures count from every address (guesses spread over
//! many addresses), with more free failures and a wait of at most ten
//! seconds: anyone can fail at an account, and its owner must still get
//! in (audit, 2026-12-22).

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;

/// An address's failures are forgotten this long after the last one.
const FORGET_AFTER_MINUTES: i64 = 15;
/// Above this many tracked addresses or accounts, forgotten ones are
/// pruned, at most once a minute.
const PRUNE_ABOVE: usize = 10_000;

/// How failures turn into waits.
#[derive(Debug, Clone, Copy)]
struct Rules {
    /// Failures allowed without any wait.
    free_failures: u32,
    /// The longest wait between attempts, seconds.
    max_delay_seconds: i64,
}

const ADDRESS_RULES: Rules = Rules {
    free_failures: 3,
    max_delay_seconds: 60,
};

const ACCOUNT_RULES: Rules = Rules {
    free_failures: 10,
    max_delay_seconds: 10,
};

/// One address's or account's recent failures.
#[derive(Debug, Clone, Copy)]
struct Failures {
    count: u32,
    /// Password checks begun and not yet ended.
    pending: u32,
    last: DateTime<Utc>,
}

impl Failures {
    /// When the next attempt is allowed: the free failures, then 1, 2,
    /// 4 ... seconds after the last one, up to the rules' longest wait.
    fn next_allowed(self, rules: Rules) -> DateTime<Utc> {
        let count = self.count.saturating_add(self.pending);
        if count < rules.free_failures {
            return self.last;
        }
        let exponent = (count - rules.free_failures).min(6);
        let seconds = (1_i64 << exponent).min(rules.max_delay_seconds);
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

/// The failures of one kind of key.
#[derive(Debug)]
struct Table<K> {
    rules: Rules,
    failures: HashMap<K, Failures>,
    last_prune: Option<DateTime<Utc>>,
}

impl<K: Eq + Hash> Table<K> {
    fn new(rules: Rules) -> Self {
        Self {
            rules,
            failures: HashMap::new(),
            last_prune: None,
        }
    }

    fn check(&self, key: &K, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        match self.failures.get(key) {
            Some(failures) => wait(*failures, self.rules, now),
            None => Ok(()),
        }
    }

    fn begin(&mut self, key: K, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        let rules = self.rules;
        let entry = self.entry(key, now);
        wait(*entry, rules, now)?;
        entry.pending = entry.pending.saturating_add(1);
        entry.last = now;
        Ok(())
    }

    fn record_failure(&mut self, key: K, now: DateTime<Utc>) {
        let entry = self.entry(key, now);
        entry.pending = entry.pending.saturating_sub(1);
        entry.count = entry.count.saturating_add(1);
        entry.last = now;
    }

    fn release(&mut self, key: &K) {
        if let Some(entry) = self.failures.get_mut(key) {
            entry.pending = entry.pending.saturating_sub(1);
        }
    }

    /// The entry of `key`, made or restarted when forgotten (pruning the
    /// forgotten ones when there are many, at most once a minute).
    fn entry(&mut self, key: K, now: DateTime<Utc>) -> &mut Failures {
        let due = self
            .last_prune
            .is_none_or(|last| now - last > Duration::minutes(1));
        if self.failures.len() > PRUNE_ABOVE && due {
            self.failures
                .retain(|_, entry| !entry.forgotten(now) || entry.pending > 0);
            self.last_prune = Some(now);
        }
        let entry = self.failures.entry(key).or_insert(Failures {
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
}

/// Failed logins per client address and per account, in memory.
#[derive(Debug)]
pub struct LoginThrottle {
    addresses: Mutex<Table<IpAddr>>,
    accounts: Mutex<Table<String>>,
}

impl Default for LoginThrottle {
    fn default() -> Self {
        Self {
            addresses: Mutex::new(Table::new(ADDRESS_RULES)),
            accounts: Mutex::new(Table::new(ACCOUNT_RULES)),
        }
    }
}

impl LoginThrottle {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn addresses(&self) -> MutexGuard<'_, Table<IpAddr>> {
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn accounts(&self) -> MutexGuard<'_, Table<String>> {
        self.accounts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `address` may try now.
    ///
    /// # Errors
    /// It must wait; the error says how long.
    pub fn check(&self, address: IpAddr, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        self.addresses().check(&key(address), now)
    }

    /// Like [`Self::check`], and when allowed, a password check begins:
    /// it counts as a failure until [`Self::record_failure`],
    /// [`Self::record_success`] or [`Self::release`] ends it.
    ///
    /// # Errors
    /// It must wait; the error says how long.
    pub fn begin(&self, address: IpAddr, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        self.addresses().begin(key(address), now)
    }

    /// A wrong user name or password from `address` (ending a check
    /// begun, if any).
    pub fn record_failure(&self, address: IpAddr, now: DateTime<Utc>) {
        self.addresses().record_failure(key(address), now);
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
        self.addresses().release(&key(address));
    }

    /// [`Self::begin`] for an account (its user name, any case).
    ///
    /// # Errors
    /// It must wait; the error says how long.
    pub fn begin_account(&self, account: &str, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        self.accounts().begin(account.to_lowercase(), now)
    }

    /// [`Self::record_failure`] for an account.
    pub fn record_account_failure(&self, account: &str, now: DateTime<Utc>) {
        self.accounts().record_failure(account.to_lowercase(), now);
    }

    /// [`Self::release`] for an account (a success, or no verdict). A
    /// success leaves the account's failures, as for addresses.
    pub fn release_account(&self, account: &str) {
        self.accounts().release(&account.to_lowercase());
    }
}

/// `Ok` when `failures` allow an attempt at `now`, else the wait.
fn wait(failures: Failures, rules: Rules, now: DateTime<Utc>) -> Result<(), RetryAfter> {
    let allowed = failures.next_allowed(rules);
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
    fn an_account_counts_from_every_address_with_a_short_wait() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        for _ in 0..10 {
            assert_eq!(throttle.begin_account("Admin", now), Ok(()));
            throttle.record_account_failure("Admin", now);
        }
        assert_eq!(
            throttle.begin_account("admin", now),
            Err(RetryAfter { seconds: 1 }),
            "any case"
        );
        for _ in 0..20 {
            throttle.record_account_failure("admin", now);
        }
        assert_eq!(
            throttle.begin_account("admin", now),
            Err(RetryAfter { seconds: 10 }),
            "capped at ten seconds"
        );
        assert_eq!(throttle.begin_account("erin", now), Ok(()), "per account");
        let later = now + Duration::seconds(10);
        assert_eq!(throttle.begin_account("admin", later), Ok(()));
        throttle.release_account("admin");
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
