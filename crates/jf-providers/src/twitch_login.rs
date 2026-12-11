//! `TwitchLogin`: the name in a Twitch channel's address, which
//! rustpiped's Twitch playback routes take (not the numeric id).

/// A Twitch login (`RemoteChannel::handle`, `LiveChannel::login`). It can
/// change, so channels are kept by their numeric id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TwitchLogin(String);

impl TwitchLogin {
    #[must_use]
    pub const fn new(login: String) -> Self {
        Self(login)
    }

    /// The login as rustpiped sent it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
