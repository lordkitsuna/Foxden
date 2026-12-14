//! `TwitchVod`: one saved broadcast in a Twitch channel's list
//! (`/x/channels/twitch/{login}/videos`).

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

use crate::RemoteThumbnail;
use crate::wire_values;

/// A saved broadcast (VOD) of a Twitch channel.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwitchVod {
    /// The numeric VOD id, which its playlist takes.
    pub id: String,
    /// Empty when rustpiped has none.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub title: String,
    /// When the broadcast started.
    #[serde(default, deserialize_with = "wire_values::time_unless_unset")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        rename = "lengthSeconds",
        deserialize_with = "wire_values::seconds_unless_negative"
    )]
    pub length: Option<Duration>,
    /// Three proxied sizes (Twitch's raw `thumbnail` template is not
    /// read).
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub thumbnails: Vec<RemoteThumbnail>,
    /// Twitch deletes the VOD then.
    #[serde(default, deserialize_with = "wire_values::time_unless_unset")]
    pub expires_at: Option<DateTime<Utc>>,
    /// The category played.
    #[serde(default)]
    pub game: Option<String>,
}

/// One page of a channel's saved broadcasts, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwitchVodPage {
    pub items: Vec<TwitchVod>,
    /// The next page's position; `None` on the last.
    #[serde(default)]
    pub next_cursor: Option<String>,
}
