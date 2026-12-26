//! `QuickConnect`: pending and authorized QuickConnect requests, in memory
//! (Jellyfin `QuickConnectManager`).

use std::collections::HashMap;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use foxden_model::generated::objects::AuthenticationResult;
use foxden_model::generated::objects::QuickConnectResult;
use thiserror::Error;

use crate::ClientFields;

/// Requests and authorized secrets expire after this long.
const TIMEOUT_MINUTES: i64 = 10;
/// The most requests kept at once. Anyone may start one, and a code
/// typed wrong could match another's; this keeps that chance under one in
/// 900 and memory bounded (Jellyfin has no limit).
const MAX_REQUESTS: usize = 1_000;
/// The most requests waiting for a code from one client address (IPv6 by
/// its /64), so one client cannot take every place in [`MAX_REQUESTS`]
/// (audit, 2026-12-25). Authorized requests do not count.
const MAX_REQUESTS_PER_CLIENT: usize = 5;
/// The longest client fields kept, in characters: the device columns'
/// limits (`devices.app_name`, `app_version`, `device_name`,
/// `device_id`), which a session started from the request keeps too.
const MAX_APP_CHARS: usize = 64;
const MAX_APP_VERSION_CHARS: usize = 32;
const MAX_DEVICE_NAME_CHARS: usize = 64;
const MAX_DEVICE_ID_CHARS: usize = 256;
/// Wrong codes the server takes in a minute, from anyone; past them every
/// code waits (outside review, 2026-12-24). The login throttle holds back
/// one address; this bounds guessing from many: at most 200 guesses of
/// 900 000 codes in a code's ten minutes (Jellyfin has no limit).
const MAX_WRONG_CODES_PER_MINUTE: usize = 20;

/// Why a QuickConnect operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum QuickConnectError {
    /// `ResourceNotFoundException` (404).
    #[error("Unable to find request")]
    NotFound,
    /// 409 (Jellyfin: `InvalidOperationException`, 500).
    #[error("Request is already authorized")]
    AlreadyAuthorized,
    /// [`MAX_REQUESTS`] are pending, or [`MAX_REQUESTS_PER_CLIENT`] from
    /// the client's address: 503 (ours).
    #[error("Too many Quick Connect requests are pending")]
    Busy,
    /// [`MAX_WRONG_CODES_PER_MINUTE`] wrong codes in the last minute: 429
    /// (ours) until the oldest is a minute old.
    #[error("Too many wrong Quick Connect codes")]
    WrongCodes { retry_after_seconds: i64 },
}

/// An authorized request's login, kept until it expires.
#[derive(Debug, Clone)]
struct AuthorizedSecret {
    authorized_at: DateTime<Utc>,
    result: AuthenticationResult,
}

/// A current request and the client address that made it.
#[derive(Debug, Clone)]
struct CurrentRequest {
    request: QuickConnectResult,
    /// By its /64 for IPv6 (`foxden_auth::address_key`).
    client: IpAddr,
}

#[derive(Debug, Default)]
struct Requests {
    /// Pending (and recently authorized) requests by code.
    current: HashMap<String, CurrentRequest>,
    /// Logins by secret.
    authorized: HashMap<String, AuthorizedSecret>,
    /// When the wrong codes of the last minute were tried, oldest first.
    wrong_codes: VecDeque<DateTime<Utc>>,
}

impl Requests {
    /// `ExpireRequests`: drops requests added and logins made more than ten
    /// minutes before `now`.
    fn expire(&mut self, now: DateTime<Utc>) {
        let minimum = now - Duration::minutes(TIMEOUT_MINUTES);
        self.current
            .retain(|_, current| current.request.date_added.into_datetime() >= minimum);
        self.authorized
            .retain(|_, secret| secret.authorized_at >= minimum);
    }

    /// `Err` while [`MAX_WRONG_CODES_PER_MINUTE`] wrong codes were tried
    /// in the minute before `now`.
    fn check_wrong_codes(&mut self, now: DateTime<Utc>) -> Result<(), QuickConnectError> {
        let minute = Duration::minutes(1);
        while self
            .wrong_codes
            .front()
            .is_some_and(|&tried| now - tried >= minute)
        {
            self.wrong_codes.pop_front();
        }
        match self.wrong_codes.front() {
            Some(&oldest) if self.wrong_codes.len() >= MAX_WRONG_CODES_PER_MINUTE => {
                let wait = oldest + minute - now;
                Err(QuickConnectError::WrongCodes {
                    retry_after_seconds: (wait.num_milliseconds() + 999) / 1000,
                })
            }
            _ => Ok(()),
        }
    }
}

/// The QuickConnect requests.
#[derive(Debug, Default)]
pub struct QuickConnect {
    requests: Mutex<Requests>,
}

/// 32 random bytes as upper-case hex (`Convert.ToHexString`).
fn secret() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    let mut text = String::with_capacity(64);
    for byte in bytes {
        write!(text, "{byte:02X}").expect("writing to a String cannot fail");
    }
    text
}

/// The first `max_chars` characters of `text`.
fn clipped(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// `GenerateCode`: six digits from 100000 to 999999, scaled from a random
/// `u32` other than `u32::MAX`.
fn code() -> String {
    let scale = loop {
        let mut raw = [0_u8; 4];
        getrandom::fill(&mut raw).expect("the OS random source works");
        let value = u32::from_le_bytes(raw);
        if value != u32::MAX {
            break value;
        }
    };
    let (min, max) = (100_000_f64, 1_000_000_f64);
    let code = (max - min).mul_add(f64::from(scale) / f64::from(u32::MAX), min);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = ".NET's (int) cast of a value within 100000..1000000"
    )]
    let code = code as u32;
    code.to_string()
}

impl QuickConnect {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Requests> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `TryConnect`: a new request for this client, from `address`, under
    /// a code no current request has (Jellyfin replaces the request
    /// holding it, so a flood of requests could take over the code a user
    /// is about to authorize). Its client fields are cut to the device
    /// columns' lengths (Jellyfin keeps them whole).
    ///
    /// # Errors
    /// [`MAX_REQUESTS`] are current, or [`MAX_REQUESTS_PER_CLIENT`] from
    /// the address wait for a code.
    pub fn initiate(
        &self,
        client: &ClientFields,
        address: IpAddr,
        now: DateTime<Utc>,
    ) -> Result<QuickConnectResult, QuickConnectError> {
        let address = foxden_auth::address_key(address);
        let mut requests = self.lock();
        requests.expire(now);
        let waiting = requests
            .current
            .values()
            .filter(|current| current.client == address && !current.request.authenticated)
            .count();
        if requests.current.len() >= MAX_REQUESTS || waiting >= MAX_REQUESTS_PER_CLIENT {
            return Err(QuickConnectError::Busy);
        }
        let code = loop {
            let code = code();
            if !requests.current.contains_key(&code) {
                break code;
            }
        };
        let request = QuickConnectResult {
            app_name: clipped(&client.app, MAX_APP_CHARS),
            app_version: clipped(&client.app_version, MAX_APP_VERSION_CHARS),
            authenticated: false,
            code,
            date_added: now.into(),
            device_id: clipped(&client.device_id, MAX_DEVICE_ID_CHARS),
            device_name: clipped(&client.device_name, MAX_DEVICE_NAME_CHARS),
            secret: secret(),
        };
        let current = CurrentRequest {
            request: request.clone(),
            client: address,
        };
        requests.current.insert(request.code.clone(), current);
        Ok(request)
    }

    /// `CheckRequestStatus`: the request with this secret.
    ///
    /// # Errors
    /// No current request has it.
    pub fn status(
        &self,
        secret: &str,
        now: DateTime<Utc>,
    ) -> Result<QuickConnectResult, QuickConnectError> {
        let mut requests = self.lock();
        requests.expire(now);
        requests
            .current
            .values()
            .find(|current| current.request.secret == secret)
            .map(|current| current.request.clone())
            .ok_or(QuickConnectError::NotFound)
    }

    /// The first half of `AuthorizeRequest`: the pending request with this
    /// code, now set to expire a minute later than ten minutes from `now`
    /// (so clients can still see it authorized).
    ///
    /// A wrong code counts towards [`MAX_WRONG_CODES_PER_MINUTE`], past
    /// which no code is looked up.
    ///
    /// # Errors
    /// Too many wrong codes lately, no such request, or it is already
    /// authorized.
    pub fn begin_authorize(
        &self,
        code: &str,
        now: DateTime<Utc>,
    ) -> Result<QuickConnectResult, QuickConnectError> {
        let mut requests = self.lock();
        requests.expire(now);
        requests.check_wrong_codes(now)?;
        let requests = &mut *requests;
        let Some(current) = requests.current.get_mut(code) else {
            requests.wrong_codes.push_back(now);
            return Err(QuickConnectError::NotFound);
        };
        let request = &mut current.request;
        if request.authenticated {
            return Err(QuickConnectError::AlreadyAuthorized);
        }
        request.date_added = (now + Duration::minutes(1)).into();
        Ok(request.clone())
    }

    /// The second half: the login is kept for the secret and the request
    /// holding it marked authenticated.
    pub fn complete_authorize(
        &self,
        request: &QuickConnectResult,
        result: AuthenticationResult,
        now: DateTime<Utc>,
    ) {
        let mut requests = self.lock();
        requests.authorized.insert(
            request.secret.clone(),
            AuthorizedSecret {
                authorized_at: now,
                result,
            },
        );
        if let Some(current) = requests.current.get_mut(&request.code)
            && current.request.secret == request.secret
        {
            current.request.authenticated = true;
            current.request.date_added = request.date_added;
        }
    }

    /// `GetAuthorizedRequest`: the login made for this secret.
    ///
    /// # Errors
    /// The secret was never authorized or has expired.
    pub fn authorized(
        &self,
        secret: &str,
        now: DateTime<Utc>,
    ) -> Result<AuthenticationResult, QuickConnectError> {
        let mut requests = self.lock();
        requests.expire(now);
        requests
            .authorized
            .get(secret)
            .map(|secret| secret.result.clone())
            .ok_or(QuickConnectError::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> ClientFields {
        ClientFields {
            app: "TV".to_owned(),
            app_version: "1".to_owned(),
            device_id: "tv-1".to_owned(),
            device_name: "Television".to_owned(),
        }
    }

    fn address() -> IpAddr {
        IpAddr::from([203, 0, 113, 7])
    }

    #[test]
    fn codes_and_secrets_look_like_jellyfins() {
        for _ in 0..200 {
            let code: u32 = code().parse().expect("digits");
            assert!((100_000..=999_999).contains(&code), "{code}");
        }
        let secret = secret();
        assert_eq!(secret.len(), 64);
        assert!(
            secret
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
        );
    }

    #[test]
    fn requests_expire_after_ten_minutes() {
        let quick_connect = QuickConnect::new();
        let start = Utc::now();
        let request = quick_connect
            .initiate(&client(), address(), start)
            .expect("room");
        let later = start + Duration::minutes(9);
        assert_eq!(
            quick_connect.status(&request.secret, later),
            Ok(request.clone())
        );
        let expired = start + Duration::minutes(11);
        assert_eq!(
            quick_connect.status(&request.secret, expired),
            Err(QuickConnectError::NotFound)
        );
    }

    #[test]
    fn authorizing_extends_the_request_and_keeps_the_login() {
        let quick_connect = QuickConnect::new();
        let start = Utc::now();
        let request = quick_connect
            .initiate(&client(), address(), start)
            .expect("room");
        let at = start + Duration::minutes(9);
        let pending = quick_connect
            .begin_authorize(&request.code, at)
            .expect("pending");
        quick_connect.complete_authorize(&pending, AuthenticationResult::default(), at);
        assert_eq!(
            quick_connect.begin_authorize(&request.code, at),
            Err(QuickConnectError::AlreadyAuthorized)
        );
        let after = start + Duration::minutes(19);
        let status = quick_connect
            .status(&request.secret, after)
            .expect("still there");
        assert!(status.authenticated);
        assert!(quick_connect.authorized(&request.secret, after).is_ok());
        let gone = start + Duration::minutes(21);
        assert_eq!(
            quick_connect.authorized(&request.secret, gone).err(),
            Some(QuickConnectError::NotFound)
        );
    }

    #[test]
    fn codes_are_never_shared_and_requests_are_capped() {
        let quick_connect = QuickConnect::new();
        let start = Utc::now();
        let mut codes = std::collections::HashSet::new();
        for index in 0..u32::try_from(MAX_REQUESTS).expect("fits") {
            let from = IpAddr::from(index.to_be_bytes());
            let request = quick_connect
                .initiate(&client(), from, start)
                .expect("room");
            assert!(
                codes.insert(request.code),
                "a code in use is not given again"
            );
        }
        assert_eq!(
            quick_connect.initiate(&client(), address(), start),
            Err(QuickConnectError::Busy)
        );
        let later = start + Duration::minutes(11);
        assert!(
            quick_connect.initiate(&client(), address(), later).is_ok(),
            "room again once they expire"
        );
    }

    #[test]
    fn one_client_waits_for_a_few_codes_at_most() {
        let quick_connect = QuickConnect::new();
        let start = Utc::now();
        let one: IpAddr = "2001:db8:1:2::1".parse().expect("an address");
        let first = quick_connect.initiate(&client(), one, start).expect("room");
        for _ in 1..MAX_REQUESTS_PER_CLIENT {
            quick_connect.initiate(&client(), one, start).expect("room");
        }
        let same_network: IpAddr = "2001:db8:1:2::99".parse().expect("an address");
        assert_eq!(
            quick_connect.initiate(&client(), same_network, start),
            Err(QuickConnectError::Busy),
            "the same /64"
        );
        assert!(
            quick_connect.initiate(&client(), address(), start).is_ok(),
            "another client still gets a code"
        );
        let pending = quick_connect
            .begin_authorize(&first.code, start)
            .expect("pending");
        quick_connect.complete_authorize(&pending, AuthenticationResult::default(), start);
        assert!(
            quick_connect.initiate(&client(), one, start).is_ok(),
            "an authorized request waits no more"
        );
        let later = start + Duration::minutes(11);
        assert!(
            quick_connect.initiate(&client(), one, later).is_ok(),
            "room again once they expire"
        );
    }

    #[test]
    fn client_fields_are_cut_to_the_device_columns() {
        let quick_connect = QuickConnect::new();
        let long = ClientFields {
            app: "a".repeat(100),
            app_version: "é".repeat(100),
            device_id: "d".repeat(1000),
            device_name: "n".repeat(100),
        };
        let request = quick_connect
            .initiate(&long, address(), Utc::now())
            .expect("room");
        assert_eq!(request.app_name, "a".repeat(MAX_APP_CHARS));
        assert_eq!(request.app_version, "é".repeat(MAX_APP_VERSION_CHARS));
        assert_eq!(request.device_id, "d".repeat(MAX_DEVICE_ID_CHARS));
        assert_eq!(request.device_name, "n".repeat(MAX_DEVICE_NAME_CHARS));
        let status = quick_connect
            .status(&request.secret, Utc::now())
            .expect("kept");
        assert_eq!(status, request, "kept as answered");
    }
    #[test]
    fn wrong_codes_from_anyone_hold_back_every_code() {
        let quick_connect = QuickConnect::new();
        let now = Utc::now();
        let request = quick_connect
            .initiate(&client(), address(), now)
            .expect("room");
        let wrong = if request.code == "100000" {
            "100001"
        } else {
            "100000"
        };
        for _ in 0..MAX_WRONG_CODES_PER_MINUTE {
            assert_eq!(
                quick_connect.begin_authorize(wrong, now),
                Err(QuickConnectError::NotFound)
            );
        }
        assert_eq!(
            quick_connect.begin_authorize(&request.code, now + Duration::seconds(10)),
            Err(QuickConnectError::WrongCodes {
                retry_after_seconds: 50
            }),
            "even the right code waits"
        );
        let later = now + Duration::minutes(1);
        let authorized = quick_connect
            .begin_authorize(&request.code, later)
            .expect("a minute on");
        assert_eq!(authorized.code, request.code);
    }
}
