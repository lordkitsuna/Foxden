//! What adding items to a playlist adds (`PlaylistManager`'s
//! `GetPlaylistItems` and `AddToPlaylistInternal`, `Playlist`'s expansion
//! of artists, genres and folders).

use std::collections::HashMap;
use std::collections::HashSet;

use axum::http::StatusCode;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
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

use crate::ApiError;
use crate::AppState;
use crate::images::folder_image_refresh;
use crate::items::item_list;

/// The most ids one request may add to a playlist: each may stand for a
/// whole library, so a list without bound would cost a query each.
pub const MAX_ADDED_IDS: usize = 10_000;

/// The ids of the playable items `ids` stand for, in order, each once:
/// songs of a music genre or artist, the songs and videos below a
/// folder, else the item itself; only items `user` may see (all without
/// a user) that can be in a playlist. Unknown ids are skipped, and an id
/// given again adds nothing more.
///
/// # Errors
/// More than [`MAX_ADDED_IDS`] ids (400), or a query fails.
pub async fn expand(
    state: &AppState,
    user: Option<&UserDetails>,
    ids: &[ItemId],
) -> Result<Vec<ItemId>, ApiError> {
    let asked = distinct_ids(ids)?;
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    // One lookup for every id, without lists (kinds, names and folder
    // flags decide); the expansions only for the folders, artists and
    // genres among them, as ids.
    let by_id = match user {
        Some(user) => item_list::visible_items(state, user, &asked, ItemLists::BASIC).await?,
        None => items_by_id(state, &asked).await?,
    };
    let mut added = HashSet::new();
    let mut expanded = Vec::new();
    for id in &asked {
        let Some(item) = by_id.get(id) else {
            continue;
        };
        let Some(query) = expansion_query(item, user) else {
            if supports_adding_to_playlist(item.kind) && added.insert(item.id) {
                expanded.push(item.id);
            }
            continue;
        };
        for found in state.database.items().query_ids(&query).await? {
            if added.insert(found) {
                expanded.push(found);
            }
        }
    }
    Ok(expanded)
}

/// `ids` without repeats, in order: routes check them before they
/// change anything.
///
/// # Errors
/// More than [`MAX_ADDED_IDS`] of them (400).
pub fn distinct_ids(ids: &[ItemId]) -> Result<Vec<ItemId>, ApiError> {
    let mut seen = HashSet::with_capacity(ids.len().min(MAX_ADDED_IDS));
    let mut distinct = Vec::new();
    for id in ids {
        if seen.insert(*id) {
            if distinct.len() == MAX_ADDED_IDS {
                return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
            }
            distinct.push(*id);
        }
    }
    Ok(distinct)
}

/// The items of `ids` that exist, by id, without their lists.
async fn items_by_id(state: &AppState, ids: &[ItemId]) -> Result<HashMap<ItemId, Item>, ApiError> {
    let items = state
        .database
        .items()
        .get_many_with(ids, ItemLists::BASIC)
        .await?;
    Ok(items.into_iter().map(|item| (item.id, item)).collect())
}

/// The query for the items a music genre, artist or folder stands for.
fn expansion_query(item: &Item, user: Option<&UserDetails>) -> Option<ItemQuery> {
    let base = ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let music_order = vec![
        ascending(ItemSortField::AlbumArtist),
        ascending(ItemSortField::Album),
        ascending(ItemSortField::SortName),
    ];
    match item.kind {
        ItemKind::MusicGenre => Some(ItemQuery {
            include_kinds: vec![ItemKind::Audio],
            values: ValueFilters {
                genres: vec![item.names.name.clone()],
                ..ValueFilters::default()
            },
            sort: music_order,
            ..base
        }),
        ItemKind::MusicArtist => Some(ItemQuery {
            include_kinds: vec![ItemKind::Audio],
            values: ValueFilters {
                artist_ids: vec![item.id],
                ..ValueFilters::default()
            },
            sort: music_order,
            ..base
        }),
        _ if item.is_folder => Some(ItemQuery {
            parent: Some(ParentFilter::Descendants(item.id)),
            include_kinds: PLAYLIST_KINDS.to_vec(),
            is_folder: Some(false),
            media_types: vec![MediaType::Audio, MediaType::Video],
            sort: vec![ascending(ItemSortField::SortName)],
            ..base
        }),
        _ => None,
    }
}

const fn ascending(field: ItemSortField) -> SortSpec {
    SortSpec {
        field,
        direction: SortDirection::Ascending,
    }
}

/// The kinds that may be in a playlist (`SupportsAddingToPlaylist`, for
/// what is left after expansion).
const PLAYLIST_KINDS: [ItemKind; 7] = [
    ItemKind::Audio,
    ItemKind::AudioBook,
    ItemKind::Movie,
    ItemKind::Episode,
    ItemKind::Video,
    ItemKind::MusicVideo,
    ItemKind::Trailer,
];

/// `SupportsAddingToPlaylist`.
fn supports_adding_to_playlist(kind: ItemKind) -> bool {
    PLAYLIST_KINDS.contains(&kind)
}

/// Appends the items `ids` stand for to the playlist, each once and only
/// if not already in it, and sets its last media added date when any was
/// added.
///
/// # Errors
/// More than [`MAX_ADDED_IDS`] ids (400), or a query fails.
pub async fn add(
    state: &AppState,
    playlist: &mut Item,
    user: Option<&UserDetails>,
    ids: &[ItemId],
) -> Result<(), ApiError> {
    let repository = state.database.linked_children();
    let mut children = repository.children(playlist.id).await?;
    let mut present: HashSet<ItemId> = children.iter().copied().collect();
    let before = children.len();
    for id in expand(state, user, ids).await? {
        if present.insert(id) {
            children.push(id);
        }
    }
    if children.len() == before {
        return Ok(());
    }
    repository.set_children(playlist.id, &children).await?;
    playlist.dates.date_last_media_added = Some(Utc::now());
    state.database.items().save(playlist).await?;
    folder_image_refresh::queue(state, playlist.id);
    Ok(())
}

/// `CreatePlaylist`'s media type when none is given: that of the first
/// item that tells (artists, albums and music genres are audio, genres
/// video, folders that of their first playable item); audio otherwise.
///
/// # Errors
/// An id names no item (`ArgumentException`, 400), more than
/// [`MAX_ADDED_IDS`] are given (400), or a query fails.
pub async fn media_type_for(state: &AppState, ids: &[ItemId]) -> Result<MediaType, ApiError> {
    let by_id = items_by_id(state, &distinct_ids(ids)?).await?;
    for id in ids {
        let item = by_id
            .get(id)
            .ok_or(ApiError::Exception(axum::http::StatusCode::BAD_REQUEST))?;
        if let Some(media_type) = item.media_type.filter(|kind| *kind != MediaType::Unknown) {
            return Ok(media_type);
        }
        match item.kind {
            ItemKind::MusicArtist | ItemKind::MusicAlbum | ItemKind::MusicGenre => {
                return Ok(MediaType::Audio);
            }
            ItemKind::Genre => return Ok(MediaType::Video),
            _ if item.is_folder => {
                if let Some(media_type) = first_playable_media_type(state, item).await? {
                    return Ok(media_type);
                }
            }
            _ => {}
        }
    }
    Ok(MediaType::Audio)
}

/// The media type of the first playable item below `folder`.
async fn first_playable_media_type(
    state: &AppState,
    folder: &Item,
) -> Result<Option<MediaType>, ApiError> {
    let query = ItemQuery {
        parent: Some(ParentFilter::Descendants(folder.id)),
        is_folder: Some(false),
        media_types: vec![MediaType::Audio, MediaType::Video],
        sort: vec![ascending(ItemSortField::SortName)],
        limit: Some(1),
        total_count: TotalCount::Skip,
        lists: ItemLists::BASIC,
        ..ItemQuery::default()
    };
    let items = state.database.items().query_items(&query).await?;
    Ok(items.into_iter().find_map(|item| item.media_type))
}
