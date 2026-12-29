//! `TwitchVod`: one saved broadcast in a Twitch channel's list
//! (`/x/channels/twitch/{login}/videos`).

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

use crate::RemoteItem;
use crate::RemoteItemKind;
use crate::RemoteService;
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

impl TwitchVod {
    /// The VOD as the feed would send it, for `channel_id`'s channel:
    /// a `Vod` item, keyed `vod-<id>` (the feed keys a broadcast by its
    /// start; a library keys VODs by their own id).
    #[must_use]
    pub fn to_remote_item(&self, channel_id: &str) -> RemoteItem {
        let started = self.created_at;
        RemoteItem {
            service: RemoteService::Twitch,
            channel_id: channel_id.to_owned(),
            id: format!("vod-{}", self.id),
            kind: RemoteItemKind::Vod,
            title: self.title.clone(),
            thumbnail: None,
            thumbnail_fallback: None,
            thumbnails: self.thumbnails.clone(),
            uploader_name: None,
            uploader_avatar: None,
            short_description: None,
            duration: self.length,
            views: None,
            uploaded: None,
            discovered_at: started.unwrap_or_default(),
            scheduled_start: None,
            live: false,
            started,
            viewers: None,
            login: None,
            game: self.game.clone(),
            vod_id: Some(self.id.clone()),
            expires_at: self.expires_at,
            members_only: None,
            age_restricted: None,
            is_short: false,
        }
    }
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
