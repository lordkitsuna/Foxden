//! `RemoteItem`: one video or broadcast in rustpiped's `/x/feed`.

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

use crate::RemoteService;
use crate::wire_values;

/// What an item is, and so how (and whether) it plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteItemKind {
    /// A YouTube upload, including the recording of a past stream.
    Video,
    /// A scheduled YouTube premiere or stream, not playable yet.
    Upcoming,
    /// A broadcast; playable while `live` is true. Twitch items keep
    /// this kind after the broadcast until rustpiped's `twitchArtwork`
    /// part ships.
    Live,
    /// Planned (`twitchArtwork`): a finished Twitch broadcast with a VOD.
    Vod,
    /// Planned (`twitchArtwork`): a finished Twitch broadcast without one.
    Ended,
    /// A kind added later: kept, not playable.
    #[serde(other)]
    Unknown,
}

/// One picture size of an item.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteThumbnail {
    /// A proxied image address.
    pub url: String,
    pub width: u32,
    pub height: u32,
}

/// A video or broadcast. It is identified by `service`, `channel_id`
/// and `id` together: a Twitch broadcast id (`live-<started ms>`) is
/// unique only within its channel. Fields rustpiped has not shipped yet
/// read as `None` (or empty, or false).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteItem {
    pub service: RemoteService,
    /// The channel it belongs to (`RemoteChannel::id`).
    pub channel_id: String,
    /// The video id (YouTube) or broadcast id (Twitch).
    pub id: String,
    pub kind: RemoteItemKind,
    /// Empty when rustpiped has none.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub title: String,
    /// A proxied image address. Twitch: planned.
    #[serde(default)]
    pub thumbnail: Option<String>,
    /// Planned for Twitch: fixed sizes, to choose from.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub thumbnails: Vec<RemoteThumbnail>,
    /// The channel's name. Twitch: planned.
    #[serde(default)]
    pub uploader_name: Option<String>,
    /// The channel's picture. Twitch: planned.
    #[serde(default)]
    pub uploader_avatar: Option<String>,
    /// The first lines of the description (YouTube).
    #[serde(default)]
    pub short_description: Option<String>,
    /// `None` while live or unknown (rustpiped sends -1).
    #[serde(default, deserialize_with = "wire_values::seconds_unless_negative")]
    pub duration: Option<Duration>,
    /// `None` when unknown (rustpiped sends -1).
    #[serde(default, deserialize_with = "wire_values::count_unless_negative")]
    pub views: Option<u64>,
    /// The publish time (YouTube); Twitch broadcasts are dated by
    /// `started`.
    #[serde(default, deserialize_with = "wire_values::time_unless_unset")]
    pub uploaded: Option<DateTime<Utc>>,
    /// When rustpiped first stored the item; it orders the feed.
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub discovered_at: DateTime<Utc>,
    /// When an `Upcoming` item starts.
    #[serde(
        default,
        rename = "scheduledStartMs",
        deserialize_with = "wire_values::time_unless_unset"
    )]
    pub scheduled_start: Option<DateTime<Utc>>,
    /// Live now. YouTube: planned (`youtubeLive`).
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub live: bool,
    /// When a broadcast started.
    #[serde(
        default,
        rename = "startedMs",
        deserialize_with = "wire_values::time_unless_unset"
    )]
    pub started: Option<DateTime<Utc>>,
    /// Viewers of a live broadcast.
    #[serde(default, deserialize_with = "wire_values::count_unless_negative")]
    pub viewers: Option<u64>,
    /// Planned for Twitch: the channel's login, which its playlists take.
    #[serde(default)]
    pub login: Option<String>,
    /// Planned for Twitch: the category played.
    #[serde(default)]
    pub game: Option<String>,
    /// Planned for Twitch `Vod` items.
    #[serde(default)]
    pub vod_id: Option<String>,
    /// Planned for Twitch `Vod` items: hidden after this time.
    #[serde(default, deserialize_with = "wire_values::time_unless_unset")]
    pub expires_at: Option<DateTime<Utc>>,
    /// Planned (`itemFlags`): `None` while unknown.
    #[serde(default)]
    pub members_only: Option<bool>,
    /// Planned (`itemFlags`): `None` while unknown. Such videos cannot
    /// be played through rustpiped.
    #[serde(default)]
    pub age_restricted: Option<bool>,
    /// A YouTube Short.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub is_short: bool,
}

impl RemoteItem {
    /// The title to show: the title, else (untitled) the id.
    #[must_use]
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() {
            &self.id
        } else {
            &self.title
        }
    }
}
