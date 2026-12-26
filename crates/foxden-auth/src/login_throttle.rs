//! `LoginThrottle`: growing delays after failed logins from one client
//! address (M1 review, C), and, more gently, at one account. Jellyfin has
//! no rate limit; its only defence is the per-user lockout, which anyone
//! can trigger.
//!
//! A password check in progress counts as a failure until it ends
//! ([`LoginThrottle::begin_attempt`]), so many at once from one address
//! wait like failures one after another. A check ends when its
//! [`LoginAttempt`] does, dropped with its request too, so a client gone
//! while it waits for a hashing slot leaves nothing counted, or kept, for
//! good (outside review, 2026-12-24). IPv6 addresses count by their /64,
//! which one host usually holds whole.
//!
//! An account's failures count from every address (guesses spread over
//! many addresses), with more free failures and a wait of at most ten
//! seconds (audit, 2026-12-22). Anyone can fail at an account, and its
//! owner must still get in, so the account's wait holds back only clients
//! that have not shown they may: it never applies to the local network,
//! nor to an address (by its /64) that signed in to the account in the
//! last 30 days (audit, 2026-12-23). Those clients still wait as
//! addresses. An exempt client either knew the password already or is on
//! the local network, so the exemption gives guessing from elsewhere no
//! room: an account trusts at most [`MAX_TRUSTED_ADDRESSES`] addresses.
//!
//! What anonymous requests can add is bounded: a name longer than
//! [`MAX_USERNAME_BYTES`] is never kept, accounts are kept as keyed hashes
//! of their names, forgotten entries are pruned at most once a minute
//! however few there are, and each table holds at most [`MAX_TRACKED`]
//! keys (the stalest go first; when every key has a check under way, a
//! new key waits a second instead).

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::hash::Hash;
use std::hash::RandomState;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use foxden_core::MAX_USERNAME_BYTES;

use crate::LoginAttempt;

/// An address's failures are forgotten this long after the last one.
const FORGET_AFTER_MINUTES: i64 = 15;
/// Forgotten entries are pruned at most this often, seconds.
const PRUNE_EVERY_SECONDS: i64 = 60;
/// The most addresses, accounts or accounts' trusted addresses a table
/// keeps; at this many, the stalest tenth goes before a new key is added.
const MAX_TRACKED: usize = 100_000;
/// A successful sign-in exempts its address from the account's wait this
/// long.
const TRUST_DAYS: i64 = 30;
/// The most addresses an account trusts at once; the stalest goes.
const MAX_TRUSTED_ADDRESSES: usize = 8;
/// The wait for a new key when a table is full of checks under way.
const FULL_RETRY: RetryAfter = RetryAfter { seconds: 1 };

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
    fn new(now: DateTime<Utc>) -> Self {
        Self {
            count: 0,
            pending: 0,
            last: now,
        }
    }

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

    fn begin_check(&mut self, now: DateTime<Utc>) {
        self.pending = self.pending.saturating_add(1);
        self.last = now;
    }
}

/// A refused attempt: how long until the next one is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryAfter {
    pub seconds: i64,
}

/// Where a client signs in from, for an account's wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientNetwork {
    /// The server's local network (`IsInLocalNetwork`): never held back
    /// by an account's wait.
    Local,
    /// Anywhere else.
    Remote,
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
        let entry = self.entry(key, now).ok_or(FULL_RETRY)?;
        wait(*entry, rules, now)?;
        entry.begin_check(now);
        Ok(())
    }

    /// [`Self::begin`] without the wait, for a client the wait does not
    /// hold back: its check still counts for the others.
    fn begin_exempt(&mut self, key: K, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        self.entry(key, now).ok_or(FULL_RETRY)?.begin_check(now);
        Ok(())
    }

    /// A failure, ending a check begun if `ends_check`.
    fn record_failure(&mut self, key: K, now: DateTime<Utc>, ends_check: bool) {
        // A key with a check under way is kept, so only a failure
        // without one can find the table full, and it is not counted.
        let Some(entry) = self.entry(key, now) else {
            return;
        };
        if ends_check {
            entry.pending = entry.pending.saturating_sub(1);
        }
        entry.count = entry.count.saturating_add(1);
        entry.last = now;
    }

    fn release(&mut self, key: &K) {
        if let Some(entry) = self.failures.get_mut(key) {
            entry.pending = entry.pending.saturating_sub(1);
        }
    }

    /// The entry of `key`, made or restarted when forgotten. Forgotten
    /// entries are pruned first (at most once a minute), and a new key
    /// makes room at [`MAX_TRACKED`]; `None` when there is none to make,
    /// every key having a check under way.
    fn entry(&mut self, key: K, now: DateTime<Utc>) -> Option<&mut Failures> {
        if prune_due(self.last_prune, now) {
            self.failures
                .retain(|_, entry| !entry.forgotten(now) || entry.pending > 0);
            self.last_prune = Some(now);
        }
        if !self.failures.contains_key(&key) {
            // Checks under way stay: their ends must find them.
            let room = make_room(&mut self.failures, |entry| {
                (entry.pending == 0).then_some(entry.last)
            });
            if !room {
                return None;
            }
        }
        let entry = self.failures.entry(key).or_insert(Failures::new(now));
        if entry.forgotten(now) && entry.pending == 0 {
            *entry = Failures::new(now);
        }
        Some(entry)
    }
}

/// An account as the throttle keeps it: a keyed hash of its name as the
/// user lookup normalizes it (`foxden_core::normalize_username`), so every
/// spelling that finds a user counts as that user (`admın` and `ſam` too),
/// and what a key costs does not depend on the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct AccountKey(u64);

/// An address (by its /64) that signed in to an account.
#[derive(Debug, Clone, Copy)]
struct TrustedAddress {
    address: IpAddr,
    last_success: DateTime<Utc>,
}

impl TrustedAddress {
    fn current(self, now: DateTime<Utc>) -> bool {
        now - self.last_success <= Duration::days(TRUST_DAYS)
    }
}

/// The accounts' failures and the addresses each account trusts.
#[derive(Debug)]
struct Accounts {
    /// Keys the hashes; made at start, so nobody can pick names that
    /// share one.
    hasher: RandomState,
    failures: Table<AccountKey>,
    trusted: HashMap<AccountKey, Vec<TrustedAddress>>,
    last_trust_prune: Option<DateTime<Utc>>,
}

impl Accounts {
    fn new() -> Self {
        Self {
            hasher: RandomState::new(),
            failures: Table::new(ACCOUNT_RULES),
            trusted: HashMap::new(),
            last_trust_prune: None,
        }
    }

    /// The key of `account` (any case), or `None` for a name longer than
    /// any user's, which a sign-in refuses without looking it up.
    fn key(&self, account: &str) -> Option<AccountKey> {
        if account.len() > MAX_USERNAME_BYTES {
            return None;
        }
        let normalized = foxden_core::normalize_username(account);
        Some(AccountKey(self.hasher.hash_one(normalized)))
    }

    fn trusts(&self, account: AccountKey, address: IpAddr, now: DateTime<Utc>) -> bool {
        self.trusted.get(&account).is_some_and(|addresses| {
            addresses
                .iter()
                .any(|trusted| trusted.address == address && trusted.current(now))
        })
    }

    /// Remembers that `address` signed in to `account` at `now`.
    fn trust(&mut self, account: AccountKey, address: IpAddr, now: DateTime<Utc>) {
        if prune_due(self.last_trust_prune, now) {
            self.trusted.retain(|_, addresses| {
                addresses.retain(|trusted| trusted.current(now));
                !addresses.is_empty()
            });
            self.last_trust_prune = Some(now);
        }
        // Every entry has a date, so there is always room.
        if !self.trusted.contains_key(&account) {
            make_room(&mut self.trusted, |addresses| {
                addresses.iter().map(|trusted| trusted.last_success).max()
            });
        }
        let addresses = self.trusted.entry(account).or_default();
        if let Some(known) = addresses
            .iter_mut()
            .find(|trusted| trusted.address == address)
        {
            known.last_success = now;
            return;
        }
        if addresses.len() >= MAX_TRUSTED_ADDRESSES
            && let Some(stalest) =
                (0..addresses.len()).min_by_key(|&index| addresses[index].last_success)
        {
            addresses.swap_remove(stalest);
        }
        addresses.push(TrustedAddress {
            address,
            last_success: now,
        });
    }
}

/// Failed logins per client address and per account, in memory.
#[derive(Debug)]
pub struct LoginThrottle {
    addresses: Mutex<Table<IpAddr>>,
    accounts: Mutex<Accounts>,
}

impl Default for LoginThrottle {
    fn default() -> Self {
        Self {
            addresses: Mutex::new(Table::new(ADDRESS_RULES)),
            accounts: Mutex::new(Accounts::new()),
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

    fn accounts(&self) -> MutexGuard<'_, Accounts> {
        self.accounts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `address` may try now.
    ///
    /// # Errors
    /// It must wait; the error says how long.
    pub fn check(&self, address: IpAddr, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        self.addresses().check(&address_key(address), now)
    }

    /// A password check from `address`, for `account` (its user name, any
    /// case) when the check has one, when both may try now: it counts as
    /// a failure of both until the attempt ends ([`LoginAttempt`]).
    ///
    /// # Errors
    /// The address or the account must wait; the error says how long.
    pub fn begin_attempt(
        &self,
        address: IpAddr,
        account: Option<&str>,
        network: ClientNetwork,
        now: DateTime<Utc>,
    ) -> Result<LoginAttempt<'_>, RetryAfter> {
        self.begin(address, now)?;
        if let Some(account) = account
            && let Err(retry) = self.begin_account(account, address, network, now)
        {
            self.release(address);
            return Err(retry);
        }
        Ok(LoginAttempt::new(self, address, account))
    }

    /// A refused sign-in from `address` that began no password check (an
    /// identity provider's refusal): a failure all the same.
    pub fn record_refusal(&self, address: IpAddr, now: DateTime<Utc>) {
        self.addresses()
            .record_failure(address_key(address), now, false);
    }

    /// Like [`Self::check`], and when allowed, a password check begins:
    /// it counts as a failure until [`Self::record_failure`],
    /// [`Self::record_success`] or [`Self::release`] ends it.
    pub(crate) fn begin(&self, address: IpAddr, now: DateTime<Utc>) -> Result<(), RetryAfter> {
        self.addresses().begin(address_key(address), now)
    }

    /// A wrong user name or password from `address` (ending a check
    /// begun, if any).
    pub(crate) fn record_failure(&self, address: IpAddr, now: DateTime<Utc>) {
        self.addresses()
            .record_failure(address_key(address), now, true);
    }

    /// A successful login from `address` ends its check. The address's
    /// failures stay until they are forgotten: clearing them would let
    /// one account's logins reset guessing at another's (and end the
    /// other checks running from it).
    pub(crate) fn record_success(&self, address: IpAddr) {
        self.release(address);
    }

    /// A check begun from `address` ended without a verdict on the
    /// password (a disabled user, a failing database).
    pub(crate) fn release(&self, address: IpAddr) {
        self.addresses().release(&address_key(address));
    }

    /// [`Self::begin`] for an account (its user name, any case), tried
    /// from `address`. The account's wait does not hold back the local
    /// network or an address that signed in to the account in the last
    /// 30 days; their checks still count for the others. A name longer
    /// than [`MAX_USERNAME_BYTES`] is not kept and never waits here: the
    /// sign-in refuses it, counted against the address.
    ///
    /// # Errors
    /// It must wait; the error says how long.
    pub(crate) fn begin_account(
        &self,
        account: &str,
        address: IpAddr,
        network: ClientNetwork,
        now: DateTime<Utc>,
    ) -> Result<(), RetryAfter> {
        let mut accounts = self.accounts();
        let Some(account) = accounts.key(account) else {
            return Ok(());
        };
        if network == ClientNetwork::Local || accounts.trusts(account, address_key(address), now) {
            return accounts.failures.begin_exempt(account, now);
        }
        accounts.failures.begin(account, now)
    }

    /// [`Self::record_failure`] for an account.
    pub(crate) fn record_account_failure(&self, account: &str, now: DateTime<Utc>) {
        let mut accounts = self.accounts();
        if let Some(account) = accounts.key(account) {
            accounts.failures.record_failure(account, now, true);
        }
    }

    /// A successful sign-in to an account from `address`: ends its check
    /// and exempts the address from the account's wait for 30 days. The
    /// account's failures stay, as an address's do.
    pub(crate) fn record_account_success(
        &self,
        account: &str,
        address: IpAddr,
        now: DateTime<Utc>,
    ) {
        let mut accounts = self.accounts();
        if let Some(account) = accounts.key(account) {
            accounts.failures.release(&account);
            accounts.trust(account, address_key(address), now);
        }
    }

    /// The account's password changed: the addresses that signed in with
    /// the old one wait like any other, except `kept` (the client that
    /// changed it, knowing both).
    pub fn forget_trusted(&self, account: &str, kept: Option<IpAddr>) {
        let mut accounts = self.accounts();
        let Some(account) = accounts.key(account) else {
            return;
        };
        let kept = kept.map(address_key);
        let Some(addresses) = accounts.trusted.get_mut(&account) else {
            return;
        };
        addresses.retain(|trusted| Some(trusted.address) == kept);
        if addresses.is_empty() {
            accounts.trusted.remove(&account);
        }
    }

    /// [`Self::release`] for an account: its check ended without a
    /// verdict on the password.
    pub(crate) fn release_account(&self, account: &str) {
        let mut accounts = self.accounts();
        if let Some(account) = accounts.key(account) {
            accounts.failures.release(&account);
        }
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

/// Whether forgotten entries are due to be pruned again.
fn prune_due(last_prune: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last_prune.is_none_or(|last| now - last >= Duration::seconds(PRUNE_EVERY_SECONDS))
}

/// At [`MAX_TRACKED`] keys, drops the stalest tenth of `map`, as
/// `last_used` dates its values (a value it gives no date stays); whether
/// a new key fits now. Only a flood of new keys within the forgetting
/// time gets here.
fn make_room<K, V>(
    map: &mut HashMap<K, V>,
    last_used: impl Fn(&V) -> Option<DateTime<Utc>>,
) -> bool {
    if map.len() < MAX_TRACKED {
        return true;
    }
    let mut dates: Vec<DateTime<Utc>> = map.values().filter_map(&last_used).collect();
    if dates.is_empty() {
        return false;
    }
    let index = (MAX_TRACKED / 10).min(dates.len() - 1);
    let (_, cutoff, _) = dates.select_nth_unstable(index);
    let cutoff = *cutoff;
    map.retain(|_, value| last_used(value).is_none_or(|last| last > cutoff));
    true
}

/// The address failures count under: IPv4 as it is, IPv6 by its /64
/// (which one host usually holds whole). Other per-client limits key
/// clients by it too.
#[must_use]
pub fn address_key(address: IpAddr) -> IpAddr {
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

    fn attacker() -> IpAddr {
        IpAddr::from([198, 51, 100, 66])
    }

    /// Fails at `account` from addresses of its own until the account's
    /// wait is ten seconds.
    fn throttle_account(throttle: &LoginThrottle, account: &str, now: DateTime<Utc>) {
        for _ in 0..30 {
            throttle.record_account_failure(account, now);
        }
        assert_eq!(
            throttle.begin_account(account, attacker(), ClientNetwork::Remote, now),
            Err(RetryAfter { seconds: 10 }),
            "the account waits"
        );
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
        let remote = ClientNetwork::Remote;
        for index in 0..10 {
            let from = IpAddr::from([198, 51, 100, index]);
            assert_eq!(throttle.begin_account("Admin", from, remote, now), Ok(()));
            throttle.record_account_failure("Admin", now);
        }
        assert_eq!(
            throttle.begin_account("admin", attacker(), remote, now),
            Err(RetryAfter { seconds: 1 }),
            "any case"
        );
        for _ in 0..20 {
            throttle.record_account_failure("admin", now);
        }
        assert_eq!(
            throttle.begin_account("admin", attacker(), remote, now),
            Err(RetryAfter { seconds: 10 }),
            "capped at ten seconds"
        );
        assert_eq!(
            throttle.begin_account("erin", attacker(), remote, now),
            Ok(()),
            "per account"
        );
        let later = now + Duration::seconds(10);
        assert_eq!(
            throttle.begin_account("admin", attacker(), remote, later),
            Ok(())
        );
        throttle.release_account("admin");
    }

    #[test]
    fn an_address_that_signed_in_skips_the_accounts_wait() {
        let throttle = LoginThrottle::new();
        let start = Utc::now();
        let remote = ClientNetwork::Remote;
        let owner: IpAddr = "2001:db8:5:6::10".parse().expect("an address");
        assert_eq!(throttle.begin_account("Erin", owner, remote, start), Ok(()));
        throttle.record_account_success("Erin", owner, start);

        let now = start + Duration::days(29);
        throttle_account(&throttle, "erin", now);
        let same_network: IpAddr = "2001:db8:5:6::99".parse().expect("an address");
        assert_eq!(
            throttle.begin_account("erin", same_network, remote, now),
            Ok(()),
            "the owner's /64 gets through"
        );
        throttle.record_account_failure("erin", now);
        assert_eq!(
            throttle.begin_account("erin", attacker(), remote, now),
            Err(RetryAfter { seconds: 10 }),
            "others still wait, the owner's attempt counting for them"
        );
        assert_eq!(
            throttle.begin_account("someone else", owner, remote, now),
            Ok(()),
            "another account, not throttled anyway"
        );
        throttle.release_account("someone else");
        throttle_account(&throttle, "someone else", now);
        assert_eq!(
            throttle.begin_account("someone else", owner, remote, now),
            Err(RetryAfter { seconds: 10 }),
            "trusted for its own account only"
        );

        let expired = start + Duration::days(31);
        throttle_account(&throttle, "erin", expired);
        assert_eq!(
            throttle.begin_account("erin", owner, remote, expired),
            Err(RetryAfter { seconds: 10 }),
            "trust ends after 30 days"
        );
    }

    #[test]
    fn a_password_change_ends_the_old_passwords_trust() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        let remote = ClientNetwork::Remote;
        let phone = IpAddr::from([203, 0, 113, 7]);
        let laptop: IpAddr = "2001:db8:1:2::5".parse().expect("an address");
        for address in [phone, laptop] {
            assert_eq!(throttle.begin_account("erin", address, remote, now), Ok(()));
            throttle.record_account_success("erin", address, now);
        }
        throttle_account(&throttle, "erin", now);
        let laptop_network: IpAddr = "2001:db8:1:2::77".parse().expect("an address");
        throttle.forget_trusted("Erin", Some(laptop_network));
        assert_eq!(
            throttle.begin_account("erin", phone, remote, now),
            Err(RetryAfter { seconds: 10 }),
            "signed in with the old password only"
        );
        assert_eq!(
            throttle.begin_account("erin", laptop, remote, now),
            Ok(()),
            "the client that changed it stays trusted"
        );
        throttle.release_account("erin");
        throttle.forget_trusted("erin", None);
        assert_eq!(
            throttle.begin_account("erin", laptop, remote, now),
            Err(RetryAfter { seconds: 10 }),
            "an administrator's reset keeps no one"
        );
    }

    #[test]
    fn the_local_network_skips_the_accounts_wait() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        throttle_account(&throttle, "erin", now);
        let lan = IpAddr::from([192, 168, 1, 20]);
        assert_eq!(
            throttle.begin_account("erin", lan, ClientNetwork::Local, now),
            Ok(())
        );
        assert_eq!(
            throttle.begin_account("erin", lan, ClientNetwork::Remote, now),
            Err(RetryAfter { seconds: 10 }),
            "the address alone is not trusted"
        );
    }

    #[test]
    fn an_account_trusts_a_few_addresses() {
        let throttle = LoginThrottle::new();
        let start = Utc::now();
        for index in 0..=MAX_TRUSTED_ADDRESSES {
            let at = start + Duration::seconds(i64::try_from(index).expect("small"));
            let from = IpAddr::from([198, 51, 100, u8::try_from(index).expect("small")]);
            throttle.record_account_success("erin", from, at);
        }
        let now = start + Duration::minutes(1);
        throttle_account(&throttle, "erin", now);
        let first = IpAddr::from([198, 51, 100, 0]);
        assert_eq!(
            throttle.begin_account("erin", first, ClientNetwork::Remote, now),
            Err(RetryAfter { seconds: 10 }),
            "the stalest went"
        );
        let last = IpAddr::from([198, 51, 100, 8]);
        assert_eq!(
            throttle.begin_account("erin", last, ClientNetwork::Remote, now),
            Ok(())
        );
    }

    #[test]
    fn an_account_counts_every_spelling_the_lookup_finds() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        // The lookup upper-cases each character: `ı` (dotless) and `i`
        // are both `I`, `ſ` (long s) and `s` both `S`.
        for _ in 0..30 {
            throttle.record_account_failure("admın", now);
        }
        assert_eq!(
            throttle.begin_account("ADMIN", attacker(), ClientNetwork::Remote, now),
            Err(RetryAfter { seconds: 10 }),
            "one budget for every spelling of the user"
        );
        let remote = ClientNetwork::Remote;
        throttle.record_account_success("sam", address(), now);
        throttle_account(&throttle, "ſam", now);
        assert_eq!(
            throttle.begin_account("SAM", address(), remote, now),
            Ok(()),
            "trusted under every spelling"
        );
        throttle.release_account("Sam");
        throttle.forget_trusted("ſAM", None);
        assert_eq!(
            throttle.begin_account("sam", address(), remote, now),
            Err(RetryAfter { seconds: 10 }),
            "and forgotten under every spelling"
        );
    }

    #[test]
    fn overlong_names_are_not_kept() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        let long = "x".repeat(MAX_USERNAME_BYTES + 1);
        for _ in 0..20 {
            assert_eq!(
                throttle.begin_account(&long, attacker(), ClientNetwork::Remote, now),
                Ok(())
            );
            throttle.record_account_failure(&long, now);
        }
        throttle.record_account_success(&long, attacker(), now);
        let accounts = throttle.accounts();
        assert!(accounts.failures.failures.is_empty(), "no failures kept");
        assert!(accounts.trusted.is_empty(), "no trust kept");
        drop(accounts);

        let longest = "x".repeat(MAX_USERNAME_BYTES);
        throttle.record_account_failure(&longest, now);
        assert_eq!(
            throttle.accounts().failures.failures.len(),
            1,
            "the longest name allowed counts"
        );
    }

    #[test]
    fn forgotten_entries_are_pruned_however_few() {
        let throttle = LoginThrottle::new();
        let start = Utc::now();
        throttle.record_failure(address(), start);
        throttle.record_account_failure("erin", start);
        let later = start + Duration::minutes(16);
        throttle.record_failure(attacker(), later);
        throttle.record_account_failure("someone else", later);
        assert_eq!(throttle.addresses().failures.len(), 1, "only the new one");
        assert_eq!(
            throttle.accounts().failures.failures.len(),
            1,
            "only the new one"
        );

        let mut table = Table::new(ADDRESS_RULES);
        table.record_failure(address(), start, true);
        table.begin(attacker(), start).expect("free");
        let soon = start + Duration::seconds(30);
        table.record_failure(IpAddr::from([192, 0, 2, 1]), soon, true);
        let much_later = start + Duration::minutes(20);
        table.record_failure(IpAddr::from([192, 0, 2, 2]), much_later, true);
        assert!(
            table.failures.contains_key(&attacker()),
            "a check under way stays"
        );
        assert!(!table.failures.contains_key(&address()), "forgotten");
        assert_eq!(table.failures.len(), 2, "{:?}", table.failures);
    }

    #[test]
    fn a_full_table_drops_its_stalest_entries() {
        let mut table = Table::new(ADDRESS_RULES);
        let start = Utc::now();
        for index in 0..u32::try_from(MAX_TRACKED).expect("fits") {
            let at = start + Duration::microseconds(i64::from(index));
            table.record_failure(IpAddr::from(index.to_be_bytes()), at, true);
        }
        assert_eq!(table.failures.len(), MAX_TRACKED);
        let newest = IpAddr::from((u32::try_from(MAX_TRACKED).expect("fits") - 1).to_be_bytes());
        let next = start + Duration::seconds(1);
        table.record_failure(attacker(), next, true);
        assert!(
            table.failures.len() <= MAX_TRACKED,
            "{} entries",
            table.failures.len()
        );
        assert!(
            table.failures.len() >= MAX_TRACKED * 9 / 10,
            "only a tenth goes: {} entries",
            table.failures.len()
        );
        assert!(
            !table.failures.contains_key(&IpAddr::from([0, 0, 0, 0])),
            "the stalest went"
        );
        assert!(table.failures.contains_key(&newest), "the newest stayed");
        assert!(table.failures.contains_key(&attacker()), "the new one");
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
    #[test]
    fn a_dropped_attempt_ends_its_check() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        for _ in 0..10 {
            let attempt = throttle
                .begin_attempt(address(), Some("gail"), ClientNetwork::Remote, now)
                .expect("no failures yet");
            // The request is dropped, its client gone, before the check ends.
            drop(attempt);
        }
        let addresses = throttle.addresses();
        assert_eq!(addresses.failures[&address_key(address())].pending, 0);
        assert_eq!(addresses.failures[&address_key(address())].count, 0);
        drop(addresses);
        let accounts = throttle.accounts();
        let account = accounts.key("gail").expect("a short name");
        assert_eq!(accounts.failures.failures[&account].pending, 0);
        drop(accounts);
        assert_eq!(
            throttle.check(address(), now),
            Ok(()),
            "nothing to wait for"
        );
    }

    #[test]
    fn an_attempt_ends_as_its_verdict() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        for _ in 0..3 {
            throttle
                .begin_attempt(address(), Some("gail"), ClientNetwork::Remote, now)
                .expect("free failures")
                .fail(now);
        }
        assert_eq!(
            throttle.check(address(), now),
            Err(RetryAfter { seconds: 1 })
        );
        let later = now + Duration::seconds(2);
        throttle
            .begin_attempt(address(), Some("gail"), ClientNetwork::Remote, later)
            .expect("waited")
            .succeed(later);
        let addresses = throttle.addresses();
        let entry = addresses.failures[&address_key(address())];
        assert_eq!((entry.pending, entry.count), (0, 3), "failures stay");
        drop(addresses);
        let accounts = throttle.accounts();
        let account = accounts.key("gail").expect("a short name");
        assert!(accounts.trusts(account, address_key(address()), later));
    }

    #[test]
    fn a_table_full_of_checks_under_way_refuses_new_keys() {
        let mut table = Table::new(ADDRESS_RULES);
        let now = Utc::now();
        for index in 0..u32::try_from(MAX_TRACKED).expect("fits") {
            table
                .begin(IpAddr::from(index.to_be_bytes()), now)
                .expect("room");
        }
        assert_eq!(table.begin(attacker(), now), Err(FULL_RETRY));
        assert_eq!(table.begin_exempt(attacker(), now), Err(FULL_RETRY));
        table.record_failure(attacker(), now, false);
        assert_eq!(table.failures.len(), MAX_TRACKED, "no key past the limit");
        // A key already there still counts.
        let first = IpAddr::from([0, 0, 0, 0]);
        table.record_failure(first, now, true);
        assert_eq!(table.failures[&first].count, 1);
        // Once a check ends, its key can make room.
        assert_eq!(table.begin(attacker(), now), Ok(()));
        assert!(table.failures.len() <= MAX_TRACKED);
    }

    #[test]
    fn a_refusal_ends_no_other_check() {
        let throttle = LoginThrottle::new();
        let now = Utc::now();
        let attempt = throttle
            .begin_attempt(address(), None, ClientNetwork::Remote, now)
            .expect("no failures yet");
        throttle.record_refusal(address(), now);
        let entry = throttle.addresses().failures[&address_key(address())];
        assert_eq!((entry.pending, entry.count), (1, 1));
        drop(attempt);
    }
}
