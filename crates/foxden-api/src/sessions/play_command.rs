//! `send_play`: `SessionManager.SendPlayCommand`. The ids are expanded
//! with the target session's user: by-name items to the non-folder items
//! tagged with them, folders to the non-folder, non-virtual items below
//! them (both by sort name), other items as they are; unknown ids drop
//! out. `PlayInstantMix` plays each item's instant mix and
//! `PlayShuffle` the shuffled items, both as `PlayNow`. A user without
//! media playback may not be sent any item (400). One episode for a user
//! with `EnableNextEpisodeAutoPlay` becomes its series' episodes from it
//! on (missing ones left out).

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_db::ValueFilters;
use foxden_model::JfGuid;
use foxden_model::generated::enums::PlayAccess;
use foxden_model::generated::enums::PlayCommand;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::PlayMessage;
use foxden_model::generated::objects::PlayRequest;
use foxden_model::generated::objects::SessionInfoDto;

use crate::ApiError;
use crate::AppState;
use crate::items::instant_mix_routes;
use crate::items::item_access;
use crate::items::item_list;
use crate::items::tv_shows_routes;
use crate::sessions::remote_control;
use crate::sessions::web_socket_connection;
use crate::users::user_checks;

/// Sends `request` to `session_id` from `controlling` (the caller's
/// session), whose user becomes `ControllingUserId` when it has one.
///
/// # Errors
/// No session `session_id` (404); the target's user may not play media
/// (400); a query fails.
pub async fn send_play(
    state: &AppState,
    controlling: Option<&SessionInfoDto>,
    session_id: &str,
    mut request: PlayRequest,
) -> Result<(), ApiError> {
    let target = remote_control::target(state, session_id)?;
    let user_id = target.info().user_id.into_uuid();
    let user = if user_id.is_nil() {
        None
    } else {
        user_checks::find_user(state, user_id).await?
    };
    let ids = request.item_ids.take().unwrap_or_default();
    let mut items = expand(state, user.as_ref(), &ids, request.play_command).await?;
    if request.play_command == PlayCommand::PlayInstantMix {
        request.play_command = PlayCommand::PlayNow;
    }
    if request.play_command == PlayCommand::PlayShuffle {
        tv_shows_routes::shuffle(&mut items);
        request.play_command = PlayCommand::PlayNow;
    }
    if let Some(user) = &user
        && !items.is_empty()
        && item_access::play_access(user) != PlayAccess::Full
    {
        // `ArgumentException`: "{user} is not allowed to play media."
        return Err(ApiError::Exception(axum::http::StatusCode::BAD_REQUEST));
    }
    let mut item_ids: Vec<JfGuid> = items
        .iter()
        .map(|item| JfGuid::from(item.id.as_uuid()))
        .collect();
    if let (Some(user), [episode]) = (&user, items.as_slice())
        && user.enable_next_episode_auto_play
        && episode.kind == ItemKind::Episode
        && let Some(following) = following_episodes(state, user, episode).await?
    {
        item_ids = following;
    }
    request.item_ids = Some(item_ids);
    if let Some(user) = controlling
        .map(|session| session.user_id)
        .filter(|user| !user.is_nil())
    {
        request.controlling_user_id = user;
    }
    let message = PlayMessage {
        data: Some(request),
        message_id: web_socket_connection::new_message_id(),
        message_type: SessionMessageType::Play,
    };
    remote_control::send(state, session_id, &message)
}

/// The items `ids` stand for (`TranslateItemForPlayback`, or
/// `TranslateItemForInstantMix` for an instant mix).
async fn expand(
    state: &AppState,
    user: Option<&UserDetails>,
    ids: &[JfGuid],
    command: PlayCommand,
) -> Result<Vec<Item>, ApiError> {
    let mut items = Vec::new();
    for id in ids {
        let Some(item) = item_list::item(state, ItemId::from_uuid(id.into_uuid())).await? else {
            tracing::error!(%id, "A nonexistent item Id was passed into TranslateItemForPlayback");
            continue;
        };
        if command == PlayCommand::PlayInstantMix {
            items.extend(instant_mix_routes::mix_from(state, user, &item, ItemLists::ALL).await?);
        } else {
            items.extend(playable(state, user, item).await?);
        }
    }
    Ok(items)
}

/// `TranslateItemForPlayback` for one item.
async fn playable(
    state: &AppState,
    user: Option<&UserDetails>,
    item: Item,
) -> Result<Vec<Item>, ApiError> {
    let tagged = tagged_filter(&item);
    if tagged.is_none() && !item.is_folder {
        return Ok(vec![item]);
    }
    let mut query = ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        is_folder: Some(false),
        is_virtual: Some(false),
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    match tagged {
        Some(Tagged {
            values,
            years,
            kinds,
        }) => {
            query.values = values;
            query.years = years;
            query.include_kinds = kinds.include;
            query.exclude_kinds = kinds.exclude;
        }
        None => query.parent = Some(ParentFilter::Descendants(item.id)),
    }
    Ok(state.database.items().query(&query).await?.items)
}

/// The kinds a by-name item's tagged items are limited to.
#[derive(Debug, Default)]
struct Kinds {
    include: Vec<ItemKind>,
    exclude: Vec<ItemKind>,
}

/// The query part a by-name item's `GetTaggedItems` sets.
#[derive(Debug)]
struct Tagged {
    values: ValueFilters,
    years: Vec<i32>,
    kinds: Kinds,
}

/// Music kinds, which `Genre` leaves out and `MusicGenre` keeps.
const MUSIC_KINDS: [ItemKind; 4] = [
    ItemKind::MusicVideo,
    ItemKind::Audio,
    ItemKind::MusicAlbum,
    ItemKind::MusicArtist,
];

/// `IItemByName.GetTaggedItems`'s filter, for by-name items.
fn tagged_filter(item: &Item) -> Option<Tagged> {
    let mut values = ValueFilters::default();
    let mut years = Vec::new();
    let mut kinds = Kinds::default();
    match item.kind {
        ItemKind::Genre => {
            values.genre_ids = vec![item.id];
            kinds.exclude = MUSIC_KINDS.to_vec();
        }
        ItemKind::MusicGenre => {
            values.genre_ids = vec![item.id];
            kinds.include = MUSIC_KINDS.to_vec();
        }
        ItemKind::Studio => values.studio_ids = vec![item.id],
        ItemKind::Person => values.person_ids = vec![item.id.as_uuid()],
        ItemKind::MusicArtist => values.artist_ids = vec![item.id],
        // `int.TryParse(Name)`; no number tags nothing.
        ItemKind::Year => years = vec![item.names.name.trim().parse().unwrap_or(i32::MIN)],
        _ => return None,
    }
    Some(Tagged {
        values,
        years,
        kinds,
    })
}

/// The series' episodes from `episode` on, missing ones left out; none
/// when the series or the episode is not found among them.
async fn following_episodes(
    state: &AppState,
    user: &UserDetails,
    episode: &Item,
) -> Result<Option<Vec<JfGuid>>, ApiError> {
    let Some(series_id) = episode.links.series_id else {
        return Ok(None);
    };
    let Some(series) = item_list::item(state, series_id).await? else {
        return Ok(None);
    };
    let episodes = tv_shows_routes::user_series_episodes(state, user, &series).await?;
    let following: Vec<JfGuid> = episodes
        .iter()
        .filter(|item| !item.is_virtual)
        .skip_while(|item| item.id != episode.id)
        .map(|item| JfGuid::from(item.id.as_uuid()))
        .collect();
    Ok((!following.is_empty()).then_some(following))
}
