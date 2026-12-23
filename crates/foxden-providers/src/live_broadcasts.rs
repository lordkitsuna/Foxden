//! Live Twitch broadcasts as episodes of their channel's series, and
//! the ended ones still held as live.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;

use chrono::Datelike;
use foxden_core::EpisodeData;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::MetadataField;
use foxden_library::build::BuildContext;
use uuid::Uuid;

use crate::LiveChannel;
use crate::RemoteItemKey;
use crate::RemoteService;
use crate::best_thumbnail;
use crate::remote_paths;
use crate::subscription_builders;

/// The ended broadcasts the library still holds as live: those of its
/// live episodes not on air now, to ask rustpiped what became of.
#[must_use]
pub fn ended_broadcasts(stored: &[Item], live: &[LiveChannel]) -> Vec<RemoteItemKey> {
    let on_air: HashSet<(String, String)> = live
        .iter()
        .filter(|channel| channel.service == RemoteService::Twitch)
        .map(|channel| (channel.id.clone(), broadcast_id(channel)))
        .collect();
    stored
        .iter()
        .filter_map(|item| remote_paths::live_broadcast(item.path.as_deref()?))
        .filter(|key| !on_air.contains(&(key.channel_id.clone(), key.id.clone())))
        .collect()
}

/// Adds an episode for each Twitch broadcast live now, and moves the
/// stored ones that ended, once rustpiped has `settled` them, to
/// `leftovers` (a saved one comes back as its VOD's episode).
pub(crate) fn place_live(
    context: &BuildContext<'_>,
    owner: Uuid,
    series: &BTreeMap<String, Item>,
    live: &[LiveChannel],
    settled: &HashSet<RemoteItemKey>,
    episodes: &mut HashMap<ItemId, Item>,
    leftovers: &mut HashMap<ItemId, Item>,
) {
    let mut on_air = HashSet::new();
    for channel in live {
        let Some(parent) = series.get(&remote_paths::channel_key(channel.service, &channel.id))
        else {
            continue;
        };
        match channel.service {
            RemoteService::Twitch => {
                let path = remote_paths::live_path(owner, &channel.id, &broadcast_id(channel));
                let id = subscription_builders::item_id(ItemKind::Episode, &path, context);
                let episode = live_item(context, parent, channel, &path, episodes.remove(&id));
                on_air.insert(id);
                episodes.insert(id, episode);
            }
            // A YouTube stream is its video: the feed's episode, or one
            // made now when the feed has not sent it yet. It becomes the
            // recording under the same id when the stream ends.
            RemoteService::Youtube => {
                let Some(video) = channel
                    .item_id
                    .as_deref()
                    .filter(|video| !video.is_empty() && !video.contains('/'))
                else {
                    continue;
                };
                let path = remote_paths::episode_path(owner, video);
                let id = subscription_builders::item_id(ItemKind::Episode, &path, context);
                episodes
                    .entry(id)
                    .or_insert_with(|| live_item(context, parent, channel, &path, None));
            }
            RemoteService::Unknown => {}
        }
    }
    let ended: Vec<ItemId> = episodes
        .iter()
        .filter(|(id, episode)| {
            !on_air.contains(*id)
                && episode
                    .path
                    .as_deref()
                    .and_then(remote_paths::live_broadcast)
                    .is_some_and(|key| settled.contains(&key))
        })
        .map(|(id, _)| *id)
        .collect();
    for id in ended {
        if let Some(episode) = episodes.remove(&id) {
            leftovers.insert(id, episode);
        }
    }
}

/// The broadcast's id: rustpiped's feed id (`live-<startedMs>`).
pub(crate) fn broadcast_id(channel: &LiveChannel) -> String {
    channel
        .item_id
        .clone()
        .or_else(|| {
            channel
                .started
                .map(|started| format!("live-{}", started.timestamp_millis()))
        })
        .unwrap_or_else(|| "live".to_owned())
}

/// A live broadcast's episode: the stored one, or a new one.
pub(crate) fn live_item(
    context: &BuildContext<'_>,
    series: &Item,
    channel: &LiveChannel,
    path: &str,
    stored: Option<Item>,
) -> Item {
    let started = channel.started.unwrap_or(context.now);
    let mut item = stored.unwrap_or_else(|| {
        subscription_builders::new_item(
            context,
            ItemKind::Episode,
            path,
            channel.display_title(),
            started,
        )
    });
    item.media_type = Some(MediaType::Video);
    item.links.series_id = Some(series.id);
    item.is_virtual = false;
    item.dates.premiere_date = Some(started);
    item.dates.production_year = Some(started.year());
    item.run_time_ticks = None;
    if item.episode.is_none() {
        item.episode = Some(EpisodeData::default());
    }
    if subscription_builders::may_set(&item, MetadataField::Name) {
        channel.display_title().clone_into(&mut item.names.name);
    }
    if !item.is_locked {
        // The live preview: its address changes every few minutes, so
        // it is shown from rustpiped rather than kept.
        let preview = best_thumbnail(&channel.thumbnails, subscription_builders::PICTURE_WIDTH)
            .or(channel.thumbnail.as_deref());
        subscription_builders::set_remote_image(
            &mut item,
            ImageType::Primary,
            preview,
            context.now,
        );
    }
    item
}
