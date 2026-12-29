//! `SubscriptionItems`: a user's rustpiped subscriptions as the items of
//! their Subscriptions library (ADR 0010): a channel is a series, each
//! year of its videos a season, a video an episode. Pure: it works on
//! what is stored and what rustpiped sent, and says what to save and
//! what to delete.
//!
//! Items have no files: their paths are `rustpiped://<owner>/...`
//! addresses, which make their ids (unique per owner) and which playback
//! reads back. An episode's user data key is its path, so its played
//! state stays with the video when a late video renumbers its season.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_library::build;
use foxden_library::build::BuildContext;
use foxden_library::build::ScannedItem;
use uuid::Uuid;

use crate::LiveChannel;
use crate::RemoteChannel;
use crate::RemoteItem;
use crate::RemoteItemKey;
use crate::RemoteItemKind;
use crate::RemoteService;
use crate::live_broadcasts;
use crate::remote_paths;
use crate::subscription_builders;

/// What a sync changes in the library.
#[derive(Debug, Default)]
pub struct SubscriptionItems {
    /// Every series, season and episode the library should hold, with
    /// their ancestors and keys.
    pub items: Vec<ScannedItem>,
    /// Stored items to delete (channels unsubscribed, empty seasons).
    pub removed: Vec<ItemId>,
}

/// The inputs of a sync.
pub struct SubscriptionInput<'a> {
    /// The library's build context (its library, sort settings, now).
    pub context: &'a BuildContext<'a>,
    /// The library's folder item.
    pub library: &'a ScannedItem,
    /// The user whose library it is.
    pub owner: Uuid,
    /// The user's channels, as rustpiped lists them now.
    pub channels: &'a [RemoteChannel],
    /// The library's stored items, its folder excluded.
    pub stored: Vec<Item>,
    /// The feed items new since the last sync.
    pub feed: &'a [RemoteItem],
    /// The channels live now (`/x/live`).
    pub live: &'a [LiveChannel],
    /// The server's `MetadataCountryCode`, for parental ratings.
    pub country: &'a str,
    /// Ended broadcasts rustpiped has settled (saved, ended or gone):
    /// their live episodes leave; others stay until it has.
    pub settled: &'a HashSet<RemoteItemKey>,
    /// Channels (`service:id`) whose older saved broadcasts this sync
    /// read: their series remember it.
    pub catalogued: &'a HashSet<String>,
}

impl SubscriptionItems {
    /// The library's items after a sync.
    #[must_use]
    pub fn build(input: SubscriptionInput<'_>) -> Self {
        let context = input.context;
        let mut stored: HashMap<ItemId, Item> = input
            .stored
            .into_iter()
            .map(|item| (item.id, item))
            .collect();
        let series = channel_series(
            context,
            input.owner,
            input.channels,
            input.catalogued,
            &mut stored,
        );
        let series_ids: HashSet<ItemId> = series.values().map(|item| item.id).collect();
        let (mut episodes, mut leftovers) = split_stored(stored, &series_ids);
        for remote in input.feed {
            let Some(parent) = series.get(&remote_paths::channel_key(
                remote.service,
                &remote.channel_id,
            )) else {
                continue;
            };
            let Some(path) = remote_paths::remote_path(input.owner, remote) else {
                continue;
            };
            let id = subscription_builders::item_id(ItemKind::Episode, &path, context);
            if !is_synced_item(remote, context.now) {
                // Found members-only (or otherwise unwanted) on a recheck.
                if let Some(stored) = episodes.remove(&id) {
                    leftovers.insert(id, stored);
                }
                continue;
            }
            let episode = subscription_builders::episode_item(
                context,
                &path,
                parent,
                remote,
                episodes.remove(&id),
            );
            episodes.insert(id, episode);
        }
        // Twitch deletes a VOD when it expires.
        let expired: Vec<ItemId> = episodes
            .values()
            .filter(|episode| {
                episode
                    .path
                    .as_deref()
                    .is_some_and(remote_paths::is_vod_path)
                    && episode.dates.end_date.is_some_and(|end| end <= context.now)
            })
            .map(|episode| episode.id)
            .collect();
        for id in expired {
            if let Some(episode) = episodes.remove(&id) {
                leftovers.insert(id, episode);
            }
        }
        live_broadcasts::place_live(
            context,
            input.owner,
            &series,
            input.live,
            input.settled,
            &mut episodes,
            &mut leftovers,
        );
        for episode in episodes.values_mut() {
            // Added when released, not when rustpiped first saw it: a
            // channel's backfill finds years-old videos, which "Recently
            // added" would put first. Every episode, every sync (stored
            // ones the feed does not send again too). A premiere to come
            // keeps its date until then: the sync's clock would change it
            // at every sync.
            if let Some(released) = episode
                .dates
                .premiere_date
                .filter(|released| *released <= context.now)
            {
                episode.dates.date_created = released;
            }
            // A premiere or stream whose time has come plays now.
            if episode.is_virtual
                && episode
                    .dates
                    .premiere_date
                    .is_some_and(|time| time <= context.now)
            {
                episode.is_virtual = false;
            }
        }
        let mut seasons = place_in_seasons(context, &series, &mut episodes, &mut leftovers);
        subscription_builders::number_episodes(&mut episodes);
        // A season of premieres still to come is unaired itself.
        for season in seasons.values_mut() {
            season.is_virtual = episodes
                .values()
                .filter(|episode| episode.links.season_id == Some(season.id))
                .all(|episode| episode.is_virtual);
        }
        let kept: HashSet<ItemId> = series_ids
            .iter()
            .copied()
            .chain(seasons.keys().copied())
            .collect();
        let removed = leftovers
            .keys()
            .copied()
            .filter(|id| !kept.contains(id))
            .collect();
        let mut items = with_ancestors(input.library, series, seasons, episodes);
        build::update_from_children(&mut items);
        build::assign_keys(&mut items, context);
        build::assign_parental_ratings(&mut items, input.country);
        for scanned in &mut items {
            if scanned.item.kind == ItemKind::Episode
                && let Some(path) = &scanned.item.path
            {
                scanned.item.user_data_key.clone_from(path);
            }
        }
        Self { items, removed }
    }
}

/// The series of the synced channels, by channel id: stored ones
/// (taken out of `stored`) brought up to date, or new.
fn channel_series(
    context: &BuildContext<'_>,
    owner: Uuid,
    channels: &[RemoteChannel],
    catalogued: &HashSet<String>,
    stored: &mut HashMap<ItemId, Item>,
) -> BTreeMap<String, Item> {
    let mut series = BTreeMap::new();
    for channel in channels.iter().filter(|channel| is_synced_channel(channel)) {
        let path = remote_paths::series_path(owner, channel.service, &channel.id);
        let id = subscription_builders::item_id(ItemKind::Series, &path, context);
        let key = remote_paths::channel_key(channel.service, &channel.id);
        let mut item =
            subscription_builders::series_item(context, owner, channel, stored.remove(&id));
        if catalogued.contains(&key) {
            item.dates.date_last_refreshed = Some(context.now);
        }
        series.insert(key, item);
    }
    series
}

/// The stored episodes of kept series, and everything else.
fn split_stored(
    stored: HashMap<ItemId, Item>,
    series: &HashSet<ItemId>,
) -> (HashMap<ItemId, Item>, HashMap<ItemId, Item>) {
    let mut episodes = HashMap::new();
    let mut leftovers = HashMap::new();
    for (id, item) in stored {
        let in_kept_series = item.links.series_id.is_some_and(|id| series.contains(&id));
        if item.kind == ItemKind::Episode && in_kept_series {
            episodes.insert(id, item);
        } else {
            leftovers.insert(id, item);
        }
    }
    (episodes, leftovers)
}

/// Puts each episode in the season of its year; the seasons, stored
/// ones taken out of `leftovers`.
fn place_in_seasons(
    context: &BuildContext<'_>,
    series: &BTreeMap<String, Item>,
    episodes: &mut HashMap<ItemId, Item>,
    leftovers: &mut HashMap<ItemId, Item>,
) -> HashMap<ItemId, Item> {
    let by_id: HashMap<ItemId, &Item> = series.values().map(|item| (item.id, item)).collect();
    let mut seasons: HashMap<ItemId, Item> = HashMap::new();
    for episode in episodes.values_mut() {
        let (Some(series_id), Some(year)) =
            (episode.links.series_id, episode.dates.production_year)
        else {
            continue;
        };
        let Some(parent) = by_id.get(&series_id) else {
            continue;
        };
        let id = subscription_builders::item_id(
            ItemKind::Season,
            &remote_paths::season_path(parent, year),
            context,
        );
        let season = seasons.entry(id).or_insert_with(|| {
            subscription_builders::season_item(context, parent, year, leftovers.remove(&id))
        });
        episode.links.parent_id = Some(season.id);
        episode.links.season_id = Some(season.id);
        episode.parent_index_number = Some(year);
    }
    seasons
}

/// The items with their ancestors: series below the library, seasons
/// below their series, episodes below their seasons.
fn with_ancestors(
    library: &ScannedItem,
    series: BTreeMap<String, Item>,
    seasons: HashMap<ItemId, Item>,
    episodes: HashMap<ItemId, Item>,
) -> Vec<ScannedItem> {
    let mut items = Vec::new();
    let mut ancestors: HashMap<ItemId, Vec<ItemId>> = HashMap::new();
    for item in series.into_values() {
        let scanned = ScannedItem::new(item, library.child_ancestors());
        ancestors.insert(scanned.item.id, scanned.child_ancestors());
        items.push(scanned);
    }
    for item in seasons.into_values() {
        let parent = item
            .links
            .series_id
            .and_then(|id| ancestors.get(&id))
            .cloned()
            .unwrap_or_default();
        let scanned = ScannedItem::new(item, parent);
        ancestors.insert(scanned.item.id, scanned.child_ancestors());
        items.push(scanned);
    }
    for item in episodes.into_values() {
        let parent = item
            .links
            .season_id
            .and_then(|id| ancestors.get(&id))
            .cloned()
            .unwrap_or_default();
        items.push(ScannedItem::new(item, parent));
    }
    items
}

/// Whether a channel's videos are synced: YouTube's and Twitch's.
fn is_synced_channel(channel: &RemoteChannel) -> bool {
    matches!(
        channel.service,
        RemoteService::Youtube | RemoteService::Twitch
    )
}

/// Whether a feed item becomes an episode: a YouTube video, a stream
/// live now (without a run time until it ends), or a scheduled
/// premiere or stream (an unaired episode until its time, as the feed
/// does not send it again), not a Short, not
/// members-only (hidden by default, P20.9c); or a saved Twitch
/// broadcast not expired. Live Twitch broadcasts come from `/x/live`.
fn is_synced_item(item: &RemoteItem, now: DateTime<Utc>) -> bool {
    match item.service {
        RemoteService::Youtube => {
            matches!(
                item.kind,
                RemoteItemKind::Video | RemoteItemKind::Upcoming | RemoteItemKind::Live
            ) && !item.is_short
                && item.members_only != Some(true)
        }
        RemoteService::Twitch => {
            item.kind == RemoteItemKind::Vod
                && item.vod_id.is_some()
                && item.expires_at.is_none_or(|expires| expires > now)
        }
        RemoteService::Unknown => false,
    }
}

/// The YouTube episodes released since `since` and not known to be
/// age-restricted, newest first: their flags are rechecked through
/// rustpiped's lookup, as it learns them only after a video is first
/// seen (the feed sends an item once).
#[must_use]
pub fn recheck_keys(stored: &[Item], since: DateTime<Utc>) -> Vec<RemoteItemKey> {
    let channels: HashMap<ItemId, &str> = stored
        .iter()
        .filter(|item| item.kind == ItemKind::Series)
        .filter_map(|item| {
            let channel = item.path.as_deref()?.split_once("/youtube/channel/")?.1;
            Some((item.id, channel))
        })
        .collect();
    let mut wanted: Vec<(DateTime<Utc>, RemoteItemKey)> = Vec::new();
    for item in stored {
        let (Some(released), Some(series)) = (item.dates.premiere_date, item.links.series_id)
        else {
            continue;
        };
        if item.kind != ItemKind::Episode
            || released < since
            || item.is_virtual
            || item.ratings.official_rating.as_deref()
                == Some(subscription_builders::AGE_RESTRICTED)
        {
            continue;
        }
        let (Some(channel), Some(video)) = (
            channels.get(&series),
            item.path
                .as_deref()
                .and_then(|path| path.split_once("/youtube/video/"))
                .map(|(_, video)| video),
        ) else {
            continue;
        };
        wanted.push((
            released,
            RemoteItemKey {
                service: RemoteService::Youtube,
                channel_id: (*channel).to_owned(),
                id: video.to_owned(),
            },
        ));
    }
    wanted.sort_unstable_by_key(|(released, _)| std::cmp::Reverse(*released));
    wanted.into_iter().map(|(_, key)| key).collect()
}
