//! The `rustpiped://` paths of a Subscriptions library's items (ADR
//! 0010): they make the items' ids (unique per owner), and playback
//! reads them back.

use foxden_core::Item;
use uuid::Uuid;

use crate::RemoteItem;
use crate::RemoteItemKey;
use crate::RemoteService;

/// The broadcast a live episode's path names.
pub(crate) fn live_broadcast(path: &str) -> Option<RemoteItemKey> {
    let (_, rest) = path.strip_prefix("rustpiped://")?.split_once('/')?;
    let (channel, broadcast) = rest.strip_prefix("twitch/live/")?.split_once('/')?;
    Some(RemoteItemKey {
        service: RemoteService::Twitch,
        channel_id: channel.to_owned(),
        id: broadcast.to_owned(),
    })
}

/// The path of a feed item's episode: by video id (YouTube) or VOD id
/// (Twitch, from the feed or a channel's list alike); None for items
/// that never become one.
pub(crate) fn remote_path(owner: Uuid, item: &RemoteItem) -> Option<String> {
    match item.service {
        RemoteService::Youtube => Some(episode_path(owner, &item.id)),
        RemoteService::Twitch => {
            let vod = item
                .vod_id
                .as_deref()
                .filter(|vod| !vod.is_empty() && !vod.contains('/'))?;
            Some(vod_path(owner, &item.channel_id, vod))
        }
        RemoteService::Unknown => None,
    }
}

/// `rustpiped://<owner>/<service>/channel/<id>`.
pub(crate) fn series_path(owner: Uuid, service: RemoteService, channel: &str) -> String {
    format!("rustpiped://{owner}/{}/channel/{channel}", service.as_str())
}

/// `rustpiped://<owner>/twitch/live/<channel>/<broadcast>`: playback
/// plays the channel's live stream.
pub(crate) fn live_path(owner: Uuid, channel: &str, broadcast: &str) -> String {
    format!("rustpiped://{owner}/twitch/live/{channel}/{broadcast}")
}

/// Whether `path` is a remote item's (rustpiped's) rather than a file's.
#[must_use]
pub fn is_remote_path(path: &str) -> bool {
    path.starts_with("rustpiped://")
}

/// Whether `path` is a live broadcast's episode.
#[must_use]
pub fn is_live_path(path: &str) -> bool {
    live_broadcast(path).is_some()
}

/// `rustpiped://<owner>/twitch/vod/<channel>/<vod>`: playback plays the
/// saved broadcast.
pub(crate) fn vod_path(owner: Uuid, channel: &str, vod: &str) -> String {
    format!("rustpiped://{owner}/twitch/vod/{channel}/{vod}")
}

pub(crate) fn is_vod_path(path: &str) -> bool {
    path.split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
        .is_some_and(|(_, rest)| rest.starts_with("twitch/vod/"))
}

/// `rustpiped://<owner>/youtube/video/<id>`: playback reads the id back.
pub(crate) fn episode_path(owner: Uuid, video: &str) -> String {
    format!("rustpiped://{owner}/youtube/video/{video}")
}

pub(crate) fn season_path(series: &Item, year: i32) -> String {
    format!("{}/{year}", series.path.as_deref().unwrap_or_default())
}

/// The series map's key of a channel: ids are unique per service only.
pub(crate) fn channel_key(service: RemoteService, channel: &str) -> String {
    format!("{}:{channel}", service.as_str())
}
