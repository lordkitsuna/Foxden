//! `LiveChannel`: a followed channel that is live now (`/x/live`).

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

use crate::RemoteService;
use crate::wire_values;

/// A channel broadcasting now. Twitch only until rustpiped's
/// `youtubeLive` part ships.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveChannel {
    pub service: RemoteService,
    /// The channel id (`RemoteChannel::id`).
    pub id: String,
    /// The Twitch login, which the live playlist takes.
    #[serde(default)]
    pub login: Option<String>,
    /// The channel's name (empty when rustpiped has none).
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub name: String,
    /// The broadcast's title (empty when rustpiped has none).
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub title: String,
    #[serde(default, deserialize_with = "wire_values::count_unless_negative")]
    pub viewers: Option<u64>,
    #[serde(
        default,
        rename = "startedMs",
        deserialize_with = "wire_values::time_unless_unset"
    )]
    pub started: Option<DateTime<Utc>>,
    /// Planned: the feed item of the current broadcast.
    #[serde(default)]
    pub item_id: Option<String>,
}

impl LiveChannel {
    /// The broadcast's title to show: the title, else the channel's name,
    /// else its id.
    #[must_use]
    pub fn display_title(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.name.is_empty() {
            &self.name
        } else {
            &self.id
        }
    }
}
