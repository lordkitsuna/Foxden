//! `ResetWarnings`: when each client address was last warned about for
//! asking for a password reset from outside the local network. Jellyfin
//! logs a warning per request; anyone may ask, so ours logs at most one a
//! minute per address (IPv6 by its /64) and keeps a bounded table (audit,
//! 2026-12-25).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;

/// How long an address's warning stands for its later requests.
const QUIET: TimeDelta = TimeDelta::minutes(1);
/// The most addresses kept; when it is full of addresses warned within
/// [`QUIET`], new addresses are not warned about.
const MAX_ADDRESSES: usize = 10_000;

/// The addresses warned about in the last minute.
#[derive(Debug, Default)]
pub struct ResetWarnings {
    warned: Mutex<HashMap<IpAddr, DateTime<Utc>>>,
}

impl ResetWarnings {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a request from `address` at `now` is to be logged: not
    /// when the address (by its /64) was logged in the minute before, or
    /// when [`MAX_ADDRESSES`] others were. Logging it counts from `now`.
    pub fn should_warn(&self, address: IpAddr, now: DateTime<Utc>) -> bool {
        let key = foxden_auth::address_key(address);
        let mut warned = self.warned.lock().unwrap_or_else(PoisonError::into_inner);
        if warned.get(&key).is_some_and(|&last| now - last < QUIET) {
            return false;
        }
        if warned.len() >= MAX_ADDRESSES && !warned.contains_key(&key) {
            warned.retain(|_, last| now - *last < QUIET);
            if warned.len() >= MAX_ADDRESSES {
                return false;
            }
        }
        warned.insert(key, now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_warned_about_once_a_minute() {
        let warnings = ResetWarnings::new();
        let start = Utc::now();
        let address = IpAddr::from([203, 0, 113, 7]);
        assert!(warnings.should_warn(address, start), "the first");
        assert!(
            !warnings.should_warn(address, start + TimeDelta::seconds(59)),
            "within the minute"
        );
        assert!(
            warnings.should_warn(IpAddr::from([198, 51, 100, 1]), start),
            "another address"
        );
        assert!(
            warnings.should_warn(address, start + TimeDelta::minutes(1)),
            "a minute on"
        );
        let one: IpAddr = "2001:db8:1:2::1".parse().expect("an address");
        let same_network: IpAddr = "2001:db8:1:2::99".parse().expect("an address");
        assert!(warnings.should_warn(one, start), "an IPv6 address");
        assert!(!warnings.should_warn(same_network, start), "the same /64");
    }

    #[test]
    fn the_table_stays_bounded() {
        let warnings = ResetWarnings::new();
        let start = Utc::now();
        for index in 0..u32::try_from(MAX_ADDRESSES).expect("fits") {
            let address = IpAddr::from(index.to_be_bytes());
            assert!(warnings.should_warn(address, start), "{address}");
        }
        let newcomer = IpAddr::from([203, 0, 113, 7]);
        assert!(
            !warnings.should_warn(newcomer, start),
            "full of addresses warned about just now"
        );
        let later = start + TimeDelta::minutes(1);
        assert!(warnings.should_warn(newcomer, later), "room once they age");
        let kept = warnings
            .warned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        assert_eq!(kept, 1, "the old ones went");
    }
}
