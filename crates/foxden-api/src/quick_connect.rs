//! `QuickConnect`: pending and authorized QuickConnect requests, in memory
//! (Jellyfin `QuickConnectManager`).

use std::collections::HashMap;
use std::fmt::Write as _;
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

/// Why a QuickConnect operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum QuickConnectError {
    /// `ResourceNotFoundException` (404).
    #[error("Unable to find request")]
    NotFound,
    /// 409 (Jellyfin: `InvalidOperationException`, 500).
    #[error("Request is already authorized")]
    AlreadyAuthorized,
}

/// An authorized request's login, kept until it expires.
#[derive(Debug, Clone)]
struct AuthorizedSecret {
    authorized_at: DateTime<Utc>,
    result: AuthenticationResult,
}

#[derive(Debug, Default)]
struct Requests {
    /// Pending (and recently authorized) requests by code.
    current: HashMap<String, QuickConnectResult>,
    /// Logins by secret.
    authorized: HashMap<String, AuthorizedSecret>,
}

impl Requests {
    /// `ExpireRequests`: drops requests added and logins made more than ten
    /// minutes before `now`.
    fn expire(&mut self, now: DateTime<Utc>) {
        let minimum = now - Duration::minutes(TIMEOUT_MINUTES);
        self.current
            .retain(|_, request| request.date_added.into_datetime() >= minimum);
        self.authorized
            .retain(|_, secret| secret.authorized_at >= minimum);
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

    /// `TryConnect`: a new request for this client.
    #[must_use]
    pub fn initiate(&self, client: &ClientFields, now: DateTime<Utc>) -> QuickConnectResult {
        let mut requests = self.lock();
        requests.expire(now);
        let request = QuickConnectResult {
            app_name: client.app.clone(),
            app_version: client.app_version.clone(),
            authenticated: false,
            code: code(),
            date_added: now.into(),
            device_id: client.device_id.clone(),
            device_name: client.device_name.clone(),
            secret: secret(),
        };
        requests
            .current
            .insert(request.code.clone(), request.clone());
        request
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
            .find(|request| request.secret == secret)
            .cloned()
            .ok_or(QuickConnectError::NotFound)
    }

    /// The first half of `AuthorizeRequest`: the pending request with this
    /// code, now set to expire a minute later than ten minutes from `now`
    /// (so clients can still see it authorized).
    ///
    /// # Errors
    /// No such request, or it is already authorized.
    pub fn begin_authorize(
        &self,
        code: &str,
        now: DateTime<Utc>,
    ) -> Result<QuickConnectResult, QuickConnectError> {
        let mut requests = self.lock();
        requests.expire(now);
        let request = requests
            .current
            .get_mut(code)
            .ok_or(QuickConnectError::NotFound)?;
        if request.authenticated {
            return Err(QuickConnectError::AlreadyAuthorized);
        }
        request.date_added = (now + Duration::minutes(1)).into();
        Ok(request.clone())
    }

    /// The second half: the login is kept for the secret and the request
    /// marked authenticated.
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
        let mut done = request.clone();
        done.authenticated = true;
        requests.current.insert(done.code.clone(), done);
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
        let request = quick_connect.initiate(&client(), start);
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
        let request = quick_connect.initiate(&client(), start);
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
}
