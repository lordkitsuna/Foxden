//! `RemoteItem`: one video or broadcast in rustpiped's `/x/feed`.

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

use crate::RemoteItemKey;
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
    /// A broadcast live now (`live` is true), YouTube or Twitch. A
    /// YouTube one becomes a `Video` under the same id when it ends.
    Live,
    /// A finished Twitch broadcast with a saved VOD (`vod_id`).
    Vod,
    /// A finished Twitch broadcast without one: not playable.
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
    /// A proxied image address. Twitch: the live preview, the VOD's
    /// picture, or the channel's avatar for an ended broadcast.
    #[serde(default)]
    pub thumbnail: Option<String>,
    /// YouTube: a picture that does not expire (`hqdefault`), for when
    /// `thumbnail` is gone (YouTube's custom thumbnails carry a signature
    /// that does, and rustpiped serves the one it first saw).
    #[serde(default)]
    pub thumbnail_fallback: Option<String>,
    /// Twitch, live or VOD: fixed sizes, to choose from.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub thumbnails: Vec<RemoteThumbnail>,
    /// The channel's name.
    #[serde(default)]
    pub uploader_name: Option<String>,
    /// The channel's picture.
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
    /// Live now.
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
    /// Twitch: the channel's login, which its live playlist takes.
    #[serde(default)]
    pub login: Option<String>,
    /// Twitch: the category played.
    #[serde(default)]
    pub game: Option<String>,
    /// Twitch `Vod` items: the saved broadcast, which its playlist takes.
    #[serde(default)]
    pub vod_id: Option<String>,
    /// Twitch `Vod` items: Twitch deletes the VOD then.
    #[serde(default, deserialize_with = "wire_values::time_unless_unset")]
    pub expires_at: Option<DateTime<Utc>>,
    /// Needs a channel membership; `None` while unknown.
    #[serde(default)]
    pub members_only: Option<bool>,
    /// `None` while unknown. Such videos cannot be played through
    /// rustpiped, by anyone.
    #[serde(default)]
    pub age_restricted: Option<bool>,
    /// A YouTube Short.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub is_short: bool,
}

impl RemoteItem {
    /// The item's key, for a lookup.
    #[must_use]
    pub fn key(&self) -> RemoteItemKey {
        RemoteItemKey {
            service: self.service,
            channel_id: self.channel_id.clone(),
            id: self.id.clone(),
        }
    }

    /// The largest of `thumbnails` at most `max_width` wide, else
    /// `thumbnail`; then `thumbnail_fallback`, as the image fetcher's
    /// alternative (`first|second`).
    #[must_use]
    pub fn picture(&self, max_width: u32) -> Option<String> {
        let first = best_thumbnail(&self.thumbnails, max_width).or(self.thumbnail.as_deref());
        let fallback = self
            .thumbnail_fallback
            .as_deref()
            .filter(|fallback| first != Some(*fallback));
        match (first, fallback) {
            (Some(first), Some(fallback)) => Some(format!("{first}|{fallback}")),
            (Some(only), None) | (None, Some(only)) => Some(only.to_owned()),
            (None, None) => None,
        }
    }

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

/// The widest of `thumbnails` at most `max_width` wide, else the
/// narrowest.
#[must_use]
pub fn best_thumbnail(thumbnails: &[RemoteThumbnail], max_width: u32) -> Option<&str> {
    thumbnails
        .iter()
        .filter(|thumbnail| thumbnail.width <= max_width)
        .max_by_key(|thumbnail| thumbnail.width)
        .or_else(|| thumbnails.iter().min_by_key(|thumbnail| thumbnail.width))
        .map(|thumbnail| thumbnail.url.as_str())
}
