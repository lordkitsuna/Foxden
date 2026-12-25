//! `LoginAttempt`: a password check the [`LoginThrottle`] counts as a
//! failure of its address (and account) until it ends.
//!
//! It ends as a failure or a success, or without a verdict (a disabled
//! user, a failing database) when it is dropped: a request dropped while
//! its check waits for a hashing slot, the client gone, ends it too, so
//! no check stays counted, and its entry kept, for good (outside review,
//! 2026-12-24).

use std::net::IpAddr;

use chrono::DateTime;
use chrono::Utc;

use crate::LoginThrottle;

/// A password check under way ([`LoginThrottle::begin_attempt`]).
#[derive(Debug)]
#[must_use = "dropping an attempt ends it without a verdict"]
pub struct LoginAttempt<'a> {
    throttle: &'a LoginThrottle,
    address: IpAddr,
    /// The account's user name, when the check has one.
    account: Option<String>,
    ended: bool,
}

impl<'a> LoginAttempt<'a> {
    pub(crate) fn new(throttle: &'a LoginThrottle, address: IpAddr, account: Option<&str>) -> Self {
        Self {
            throttle,
            address,
            account: account.map(str::to_owned),
            ended: false,
        }
    }

    /// A wrong user name or password: a failure of the address and the
    /// account.
    pub fn fail(mut self, now: DateTime<Utc>) {
        self.ended = true;
        self.throttle.record_failure(self.address, now);
        if let Some(account) = &self.account {
            self.throttle.record_account_failure(account, now);
        }
    }

    /// The password was right: the check ends, and the account exempts
    /// the address from its wait for 30 days. Earlier failures stay.
    pub fn succeed(mut self, now: DateTime<Utc>) {
        self.ended = true;
        self.throttle.record_success(self.address);
        if let Some(account) = &self.account {
            self.throttle
                .record_account_success(account, self.address, now);
        }
    }
}

impl Drop for LoginAttempt<'_> {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        self.throttle.release(self.address);
        if let Some(account) = &self.account {
            self.throttle.release_account(account);
        }
    }
}
