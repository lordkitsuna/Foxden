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
use std::path::Path;

use chrono::DateTime;
use chrono::Datelike;
use chrono::Utc;
use foxden_core::EpisodeData;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::MetadataField;
use foxden_core::PathCase;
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
use crate::best_thumbnail;

/// The widest picture taken from Twitch's fixed sizes.
const PICTURE_WIDTH: u32 = 1280;

/// The rating of an age-restricted video: an age, which every rating
/// system reads as adults only.
pub const AGE_RESTRICTED: &str = "18";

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

/// A season's episode, for numbering.
struct Placed {
    released: Option<DateTime<Utc>>,
    id: ItemId,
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
            let Some(parent) = series.get(&channel_key(remote.service, &remote.channel_id)) else {
                continue;
            };
            let Some(path) = remote_path(input.owner, remote) else {
                continue;
            };
            let id = item_id(ItemKind::Episode, &path, context);
            if !is_synced_item(remote, context.now) {
                // Found members-only (or otherwise unwanted) on a recheck.
                if let Some(stored) = episodes.remove(&id) {
                    leftovers.insert(id, stored);
                }
                continue;
            }
            let episode = episode_item(context, &path, parent, remote, episodes.remove(&id));
            episodes.insert(id, episode);
        }
        // Twitch deletes a VOD when it expires.
        let expired: Vec<ItemId> = episodes
            .values()
            .filter(|episode| {
                episode.path.as_deref().is_some_and(is_vod_path)
                    && episode.dates.end_date.is_some_and(|end| end <= context.now)
            })
            .map(|episode| episode.id)
            .collect();
        for id in expired {
            if let Some(episode) = episodes.remove(&id) {
                leftovers.insert(id, episode);
            }
        }
        place_live(
            context,
            input.owner,
            &series,
            input.live,
            input.settled,
            &mut episodes,
            &mut leftovers,
        );
        for episode in episodes.values_mut() {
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
        number_episodes(&mut episodes);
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
        let path = series_path(owner, channel.service, &channel.id);
        let id = item_id(ItemKind::Series, &path, context);
        let key = channel_key(channel.service, &channel.id);
        let mut item = series_item(context, owner, channel, stored.remove(&id));
        if catalogued.contains(&key) {
            item.dates.date_last_refreshed = Some(context.now);
        }
        series.insert(key, item);
    }
    series
}

/// The followed Twitch channels whose older saved broadcasts have not
/// been read yet (new ones, and those synced before VODs came): their
/// ids and logins.
#[must_use]
pub fn uncatalogued_twitch(
    context: &BuildContext<'_>,
    owner: Uuid,
    channels: &[RemoteChannel],
    stored: &[Item],
) -> Vec<TwitchChannel> {
    let read: HashSet<ItemId> = stored
        .iter()
        .filter(|item| item.kind == ItemKind::Series && item.dates.date_last_refreshed.is_some())
        .map(|item| item.id)
        .collect();
    let mut wanted = Vec::new();
    for channel in channels {
        let Some(login) = channel.handle.as_deref().filter(|login| !login.is_empty()) else {
            continue;
        };
        let path = series_path(owner, channel.service, &channel.id);
        if channel.service == RemoteService::Twitch
            && !read.contains(&item_id(ItemKind::Series, &path, context))
        {
            wanted.push(TwitchChannel {
                id: channel.id.clone(),
                login: login.to_owned(),
            });
        }
    }
    wanted
}

/// A followed Twitch channel: its id and login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwitchChannel {
    pub id: String,
    pub login: String,
}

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
        .filter_map(|item| live_broadcast(item.path.as_deref()?))
        .filter(|key| !on_air.contains(&(key.channel_id.clone(), key.id.clone())))
        .collect()
}

/// The broadcast a live episode's path names.
fn live_broadcast(path: &str) -> Option<RemoteItemKey> {
    let (_, rest) = path.strip_prefix("rustpiped://")?.split_once('/')?;
    let (channel, broadcast) = rest.strip_prefix("twitch/live/")?.split_once('/')?;
    Some(RemoteItemKey {
        service: RemoteService::Twitch,
        channel_id: channel.to_owned(),
        id: broadcast.to_owned(),
    })
}

/// The series map's key of a channel: ids are unique per service only.
fn channel_key(service: RemoteService, channel: &str) -> String {
    format!("{}:{channel}", service.as_str())
}

/// Adds an episode for each Twitch broadcast live now, and moves the
/// stored ones that ended, once rustpiped has `settled` them, to
/// `leftovers` (a saved one comes back as its VOD's episode).
fn place_live(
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
        let Some(parent) = series.get(&channel_key(channel.service, &channel.id)) else {
            continue;
        };
        match channel.service {
            RemoteService::Twitch => {
                let path = live_path(owner, &channel.id, &broadcast_id(channel));
                let id = item_id(ItemKind::Episode, &path, context);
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
                let path = episode_path(owner, video);
                let id = item_id(ItemKind::Episode, &path, context);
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
                    .and_then(live_broadcast)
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
fn broadcast_id(channel: &LiveChannel) -> String {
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
fn live_item(
    context: &BuildContext<'_>,
    series: &Item,
    channel: &LiveChannel,
    path: &str,
    stored: Option<Item>,
) -> Item {
    let started = channel.started.unwrap_or(context.now);
    let mut item = stored.unwrap_or_else(|| {
        new_item(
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
    if may_set(&item, MetadataField::Name) {
        channel.display_title().clone_into(&mut item.names.name);
    }
    if !item.is_locked {
        // The live preview: its address changes every few minutes, so
        // it is shown from rustpiped rather than kept.
        let preview =
            best_thumbnail(&channel.thumbnails, PICTURE_WIDTH).or(channel.thumbnail.as_deref());
        set_remote_image(&mut item, ImageType::Primary, preview, context.now);
    }
    item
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
        let id = item_id(ItemKind::Season, &season_path(parent, year), context);
        let season = seasons
            .entry(id)
            .or_insert_with(|| season_item(context, parent, year, leftovers.remove(&id)));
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

/// The path of a feed item's episode: by video id (YouTube) or VOD id
/// (Twitch, from the feed or a channel's list alike); None for items
/// that never become one.
fn remote_path(owner: Uuid, item: &RemoteItem) -> Option<String> {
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
fn series_path(owner: Uuid, service: RemoteService, channel: &str) -> String {
    format!("rustpiped://{owner}/{}/channel/{channel}", service.as_str())
}

/// `rustpiped://<owner>/twitch/live/<channel>/<broadcast>`: playback
/// plays the channel's live stream.
fn live_path(owner: Uuid, channel: &str, broadcast: &str) -> String {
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
fn vod_path(owner: Uuid, channel: &str, vod: &str) -> String {
    format!("rustpiped://{owner}/twitch/vod/{channel}/{vod}")
}

fn is_vod_path(path: &str) -> bool {
    path.split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
        .is_some_and(|(_, rest)| rest.starts_with("twitch/vod/"))
}

/// `rustpiped://<owner>/youtube/video/<id>`: playback reads the id back.
fn episode_path(owner: Uuid, video: &str) -> String {
    format!("rustpiped://{owner}/youtube/video/{video}")
}

fn season_path(series: &Item, year: i32) -> String {
    format!("{}/{year}", series.path.as_deref().unwrap_or_default())
}

/// The id of the item at `path`. YouTube ids are case-sensitive, so the
/// path always is, whatever `EnableCaseSensitiveItemIds` says (the ids
/// must not change with it: the feed would not bring the items back).
fn item_id(kind: ItemKind, path: &str, context: &BuildContext<'_>) -> ItemId {
    ItemId::from_key(
        kind,
        path,
        &context.data_dir.to_string_lossy(),
        PathCase::Sensitive,
    )
    .expect("a series, season or episode has a .NET type and a path")
}

/// A new item of `kind` at `path` in the library.
fn new_item(
    context: &BuildContext<'_>,
    kind: ItemKind,
    path: &str,
    name: &str,
    created: DateTime<Utc>,
) -> Item {
    let mut item = Item::new(item_id(kind, path, context), kind, name);
    item.path = Some(path.to_owned());
    item.links.top_parent_id = Some(context.library.id);
    item.is_folder = matches!(kind, ItemKind::Series | ItemKind::Season);
    item.dates.date_created = created;
    item.dates.date_modified = created;
    item
}

/// Whether the sync may set `field` (not locked by the user).
fn may_set(item: &Item, field: MetadataField) -> bool {
    !item.is_locked && !item.metadata.locked_fields.contains(&field)
}

/// The channel's series: the stored one brought up to date, or a new one.
fn series_item(
    context: &BuildContext<'_>,
    owner: Uuid,
    channel: &RemoteChannel,
    stored: Option<Item>,
) -> Item {
    let path = series_path(owner, channel.service, &channel.id);
    let mut item = stored.unwrap_or_else(|| {
        new_item(
            context,
            ItemKind::Series,
            &path,
            channel.display_name(),
            context.now,
        )
    });
    item.links.parent_id = Some(context.library.id);
    if may_set(&item, MetadataField::Name) {
        channel.display_name().clone_into(&mut item.names.name);
    }
    if let Some(description) = &channel.description
        && may_set(&item, MetadataField::Overview)
    {
        item.overview = Some(description.clone());
    }
    if !item.is_locked {
        set_remote_image(
            &mut item,
            ImageType::Primary,
            channel.avatar.as_deref(),
            context.now,
        );
        set_remote_image(
            &mut item,
            ImageType::Banner,
            channel.banner.as_deref(),
            context.now,
        );
    }
    item
}

/// A video's (or saved broadcast's) episode at `path`: the stored one
/// brought up to date, or a new one. Its season is set afterwards.
fn episode_item(
    context: &BuildContext<'_>,
    path: &str,
    series: &Item,
    remote: &RemoteItem,
    stored: Option<Item>,
) -> Item {
    let mut item = stored.unwrap_or_else(|| {
        new_item(
            context,
            ItemKind::Episode,
            path,
            remote.display_title(),
            remote.discovered_at,
        )
    });
    let upcoming = remote.kind == RemoteItemKind::Upcoming;
    // Twitch broadcasts have no upload time, and a YouTube stream's is
    // when it was announced: broadcasts are dated by their start.
    let released = if upcoming {
        remote.scheduled_start
    } else if remote.kind == RemoteItemKind::Live {
        remote.started.or(remote.uploaded)
    } else {
        remote.uploaded.or(remote.started)
    }
    .unwrap_or(remote.discovered_at);
    item.dates.end_date = remote.expires_at;
    item.media_type = Some(MediaType::Video);
    item.links.series_id = Some(series.id);
    item.is_virtual = upcoming && released > context.now;
    item.dates.premiere_date = Some(released);
    item.dates.production_year = Some(released.year());
    item.run_time_ticks = remote
        .duration
        .and_then(|duration| i64::try_from(duration.as_nanos() / 100).ok());
    if item.episode.is_none() {
        item.episode = Some(EpisodeData::default());
    }
    if !item.is_locked {
        if may_set(&item, MetadataField::Name) {
            remote.display_title().clone_into(&mut item.names.name);
        }
        // The feed's short description fills an empty overview only: the
        // full one, saved when the episode is opened (P20.9e), stays.
        if item.overview.is_none() && may_set(&item, MetadataField::Overview) {
            item.overview.clone_from(&remote.short_description);
        }
        set_remote_image(
            &mut item,
            ImageType::Primary,
            remote.picture(PICTURE_WIDTH),
            context.now,
        );
        if may_set(&item, MetadataField::OfficialRating) {
            rate(&mut item, remote.age_restricted);
        }
    }
    item
}

/// Rates an age-restricted video for adults (`AGE_RESTRICTED`), so
/// parental controls hide it; a video found not restricted loses that
/// rating. Unknown (`None`) changes nothing.
fn rate(item: &mut Item, age_restricted: Option<bool>) {
    match age_restricted {
        Some(true) => item.ratings.official_rating = Some(AGE_RESTRICTED.to_owned()),
        Some(false) if item.ratings.official_rating.as_deref() == Some(AGE_RESTRICTED) => {
            item.ratings.official_rating = None;
        }
        Some(false) | None => {}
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
            || item.ratings.official_rating.as_deref() == Some(AGE_RESTRICTED)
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

/// The season of `year` in `series`: stored, or new.
fn season_item(context: &BuildContext<'_>, series: &Item, year: i32, stored: Option<Item>) -> Item {
    let mut item = stored.unwrap_or_else(|| {
        new_item(
            context,
            ItemKind::Season,
            &season_path(series, year),
            &year.to_string(),
            context.now,
        )
    });
    item.links.parent_id = Some(series.id);
    item.links.series_id = Some(series.id);
    item.index_number = Some(year);
    item.dates.production_year = Some(year);
    item
}

/// Numbers each season's episodes by release, oldest first.
fn number_episodes(episodes: &mut HashMap<ItemId, Item>) {
    let mut by_season: HashMap<ItemId, Vec<Placed>> = HashMap::new();
    for episode in episodes.values() {
        if let Some(season) = episode.links.season_id {
            by_season.entry(season).or_default().push(Placed {
                released: episode.dates.premiere_date,
                id: episode.id,
            });
        }
    }
    for mut list in by_season.into_values() {
        list.sort_unstable_by_key(|placed| (placed.released, placed.id));
        for (number, placed) in (1..).zip(list) {
            if let Some(episode) = episodes.get_mut(&placed.id) {
                episode.index_number = Some(number);
            }
        }
    }
}

/// Whether the stored image `path` is the picture at `url`: the address
/// itself, or the file the sync downloaded it to (named by its hash).
#[must_use]
pub fn is_picture_of(path: &str, url: &str) -> bool {
    path == url
        || Path::new(path)
            .file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case(picture_stem(url).as_str()))
}

/// The name, without extension, of the file `url` is kept in.
#[must_use]
pub fn picture_stem(url: &str) -> String {
    foxden_core::md5_guid(url).simple().to_string()
}

/// Sets the item's `kind` image to rustpiped's picture at `url`, or
/// removes it, touching only the sync's own (`Remote`) pictures: one
/// uploaded or added otherwise stays. A new picture moves its date on,
/// so its tag changes.
fn set_remote_image(item: &mut Item, kind: ImageType, url: Option<&str>, now: DateTime<Utc>) {
    if item
        .images
        .iter()
        .any(|image| image.kind == kind && image.source != ImageSource::Remote)
    {
        return;
    }
    let position = item.images.iter().position(|image| image.kind == kind);
    match (position, url) {
        (Some(index), Some(url)) if is_picture_of(&item.images[index].path, url) => {}
        (Some(index), Some(url)) => item.images[index] = remote_image(kind, url, now),
        (None, Some(url)) => item.images.push(remote_image(kind, url, now)),
        (Some(index), None) => {
            item.images.remove(index);
        }
        (None, None) => {}
    }
}

fn remote_image(kind: ImageType, url: &str, now: DateTime<Utc>) -> ItemImage {
    ItemImage {
        kind,
        path: url.to_owned(),
        date_modified: Some(now),
        width: 0,
        height: 0,
        blurhash: None,
        source: ImageSource::Remote,
    }
}
