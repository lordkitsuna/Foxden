//! `RustpipedError`: why a rustpiped request failed, by HTTP status.

use std::time::Duration;

use thiserror::Error;

/// A failed rustpiped request. rustpiped's `message` is written for
/// people and is shown as is; the kinds follow its status codes, and
/// `reason` is its planned machine-readable cause (`age_restricted`,
/// `removed`, `offline`, ...), `None` until it ships.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum RustpipedError {
    /// 400: a bad parameter, id or cursor (a refused cursor means
    /// starting again from a time).
    #[error("rustpiped refused the request: {message}")]
    BadRequest { message: String },
    /// 401: the key is missing, unknown or revoked; the user needs a
    /// new one.
    #[error("rustpiped does not accept the API key")]
    Unauthorized,
    /// 404: no such item, channel or service.
    #[error("rustpiped does not know it: {message}")]
    NotFound {
        message: String,
        reason: Option<String>,
    },
    /// 429: wait this long before the next request.
    #[error("rustpiped asks to wait {retry_after:?}")]
    RateLimited { retry_after: Duration },
    /// 500, or 403 once rustpiped's `itemFlags` part ships: the item
    /// exists but cannot be played (age-restricted, private, ...). Not
    /// worth retrying.
    #[error("{message}")]
    Unplayable {
        message: String,
        reason: Option<String>,
    },
    /// 502: YouTube or Twitch failed; retry later.
    #[error("YouTube or Twitch failed: {message}")]
    UpstreamFailed { message: String },
    /// 503: rustpiped itself is rate-limited, or a Twitch channel is
    /// offline; retry in a few minutes.
    #[error("rustpiped is unavailable: {message}")]
    Unavailable {
        message: String,
        reason: Option<String>,
    },
    /// rustpiped could not be reached, or the connection broke.
    #[error("cannot reach rustpiped: {0}")]
    Network(String),
    /// An answer that does not follow rustpiped's guide: another status,
    /// a body that does not parse or is too large.
    #[error("unexpected answer from rustpiped: {0}")]
    InvalidAnswer(String),
    /// The configured address, or an id, does not make a usable URL.
    #[error("unusable rustpiped address: {0}")]
    InvalidAddress(String),
}

impl RustpipedError {
    /// Whether the same request may succeed later.
    #[must_use]
    pub const fn is_temporary(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. }
                | Self::UpstreamFailed { .. }
                | Self::Unavailable { .. }
                | Self::Network(_)
        )
    }
}
