//! `RemoteService`: the platform a rustpiped channel or item comes from.

use serde::Deserialize;

/// `service` in rustpiped's answers. Ids are unique only within one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteService {
    /// YouTube channels and videos.
    Youtube,
    /// Twitch channels and broadcasts.
    Twitch,
    /// A service this server does not know yet: kept apart and skipped.
    #[serde(other)]
    Unknown,
}

impl RemoteService {
    /// The name rustpiped uses (`youtube`, `twitch`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Youtube => "youtube",
            Self::Twitch => "twitch",
            Self::Unknown => "unknown",
        }
    }
}
