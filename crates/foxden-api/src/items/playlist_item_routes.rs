//! `PlaylistsController`'s item lists: reading, adding, removing and
//! moving a playlist's items.

use std::collections::HashSet;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use serde::Deserialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::images::folder_image_refresh;
use crate::items::item_list;
use crate::items::items_request;
use crate::items::playlist_items;
use crate::items::playlist_routes;
use crate::users::user_checks;

/// The playlist item routes.
pub const PLAYLIST_ITEM_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Playlists/{playlistId}/Items",
        endpoint: |filter| routing::on(filter, get_items),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Playlists/{playlistId}/Items",
        endpoint: |filter| routing::on(filter, add_items),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Playlists/{playlistId}/Items",
        endpoint: |filter| routing::on(filter, remove_items),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Playlists/{playlistId}/Items/{itemId}/Move/{newIndex}",
        endpoint: |filter| routing::on(filter, move_item),
    },
];

/// The route values of the move route.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveTarget {
    playlist_id: String,
    item_id: String,
    new_index: String,
}

/// `GET /Playlists/{playlistId}/Items` (`GetPlaylistItems`): the items
/// the user may see, in order, each with its `PlaylistItemId`. Jellyfin
/// takes any `userId`; another user's view needs an administrator here.
async fn get_items(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested = items_request::optional_guid(&params, "userId")?;
    let user_id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    let playlist =
        match playlist_routes::caller_playlist(&state, &negotiation, &raw_id, user_id).await? {
            Ok(playlist) => playlist,
            Err(response) => return Ok(response),
        };
    let user = find_user(&state, user_id).await?;
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    // The entries the user may see, by id; only the page is loaded.
    let accessible = accessible_ids(&state, playlist.item.id, user.as_ref()).await?;
    let total = accessible.len();
    let start = params.optional::<i32>("startIndex")?;
    let page = items_request::page(accessible, start, params.optional("limit")?);
    let items = state
        .database
        .items()
        .get_many_with(&page, options.item_lists())
        .await?;
    let mut dtos = item_list::item_dtos(&state, &items, &options, user.as_ref()).await?;
    for (dto, item) in dtos.iter_mut().zip(&items) {
        dto.playlist_item_id = Some(item.id.as_uuid().simple().to_string());
    }
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: start.unwrap_or(0),
        total_record_count: i32::try_from(total).unwrap_or(i32::MAX),
        items: dtos,
    })
}

async fn find_user(state: &AppState, id: Uuid) -> Result<Option<UserDetails>, ApiError> {
    if id.is_nil() {
        return Ok(None);
    }
    user_checks::find_user(state, id).await
}

/// The ids of the playlist's children that exist and `user` may see (all
/// for no user), in playlist order, each once: one id-only query.
async fn accessible_ids(
    state: &AppState,
    playlist: ItemId,
    user: Option<&UserDetails>,
) -> Result<Vec<ItemId>, ApiError> {
    let children = state.database.linked_children().children(playlist).await?;
    if children.is_empty() {
        return Ok(Vec::new());
    }
    let query = ItemQuery {
        ids: children.clone(),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let visible: HashSet<ItemId> = state
        .database
        .items()
        .query_ids(&query)
        .await?
        .into_iter()
        .collect();
    let mut seen = HashSet::with_capacity(visible.len());
    let mut accessible = Vec::with_capacity(visible.len());
    for child in children {
        if visible.contains(&child) && seen.insert(child) {
            accessible.push(child);
        }
    }
    Ok(accessible)
}

/// `POST /Playlists/{playlistId}/Items?ids=&userId=`
/// (`AddItemToPlaylist`): 204.
async fn add_items(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested = items_request::optional_guid(&params, "userId")?;
    let user_id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    let mut playlist =
        match playlist_routes::caller_playlist(&state, &negotiation, &raw_id, user_id).await? {
            Ok(playlist) => playlist,
            Err(response) => return Ok(response),
        };
    if !playlist.can_edit(user_id) {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    let ids: Vec<ItemId> = params
        .comma_list::<JfGuid>("ids")
        .into_iter()
        .map(|id| ItemId::from_uuid(id.into_uuid()))
        .collect();
    let user = find_user(&state, user_id).await?;
    playlist_items::add(&state, &mut playlist.item, user.as_ref(), &ids).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Playlists/{playlistId}/Items?entryIds=`
/// (`RemoveItemFromPlaylist`): an owner or editor, or an API key, removes
/// entries (item ids); 204.
async fn remove_items(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let caller = user_checks::principal_user_id(info);
    let playlist_id = ItemId::from_uuid(user_checks::route_guid("playlistId", &raw_id)?);
    // Without a user the caller is an API key: no playlist checks.
    if caller.is_nil() {
        if state
            .database
            .playlist_access()
            .get(playlist_id)
            .await?
            .is_none()
        {
            // `ArgumentException` caught: `NotFound()`.
            return Err(ApiError::Status(StatusCode::NOT_FOUND));
        }
    } else {
        let playlist =
            match playlist_routes::caller_playlist(&state, &negotiation, &raw_id, caller).await? {
                Ok(playlist) => playlist,
                Err(response) => return Ok(response),
            };
        if !playlist.can_edit(caller) {
            return Err(ApiError::Bare(StatusCode::FORBIDDEN));
        }
    }
    let removed: HashSet<Uuid> = params
        .comma_list::<JfGuid>("entryIds")
        .into_iter()
        .map(JfGuid::into_uuid)
        .collect();
    let repository = state.database.linked_children();
    let mut children = repository.children(playlist_id).await?;
    children.retain(|child| !removed.contains(&child.as_uuid()));
    repository.set_children(playlist_id, &children).await?;
    folder_image_refresh::queue(&state, playlist_id);
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Playlists/{playlistId}/Items/{itemId}/Move/{newIndex}`
/// (`MoveItem`): `newIndex` counts the items the caller may see; 204.
async fn move_item(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(target): Path<MoveTarget>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let new_index = target.new_index.parse::<i32>().map_err(|_| {
        ApiError::Validation(vec![(
            "newIndex".to_owned(),
            vec![format!("The value '{}' is not valid.", target.new_index)],
        )])
    })?;
    let entry = ItemId::from_uuid(user_checks::route_guid("itemId", &target.item_id)?);
    let caller = user_checks::principal_user_id(&authorized.auth.info);
    let playlist =
        match playlist_routes::caller_playlist(&state, &negotiation, &target.playlist_id, caller)
            .await?
        {
            Ok(playlist) => playlist,
            Err(response) => return Ok(response),
        };
    if !playlist.can_edit(caller) {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    let user = find_user(&state, caller).await?;
    let accessible = accessible_ids(&state, playlist.item.id, user.as_ref()).await?;
    let repository = state.database.linked_children();
    let mut children = repository.children(playlist.item.id).await?;
    if moved(&mut children, &accessible, entry, new_index) {
        repository.set_children(playlist.item.id, &children).await?;
        folder_image_refresh::queue(&state, playlist.item.id);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `PlaylistManager.MoveItemAsync` on all children: `new_index` places
/// `entry` after the accessible item before that position (or first).
/// `false` when nothing changes. Jellyfin fails (500) for a position past
/// the accessible items; such moves (and negative ones, at 0) go to the
/// end here.
fn moved(children: &mut Vec<ItemId>, accessible: &[ItemId], entry: ItemId, new_index: i32) -> bool {
    let new_index = usize::try_from(new_index).unwrap_or(0);
    if accessible.iter().position(|id| *id == entry) == Some(new_index) {
        return false;
    }
    let Some(old) = children.iter().position(|id| *id == entry) else {
        return false;
    };
    let prior = accessible
        .get(new_index.saturating_sub(1))
        .and_then(|prior| children.iter().position(|id| id == prior));
    children.remove(old);
    let Some(prior) = prior.filter(|_| new_index < children.len()) else {
        children.push(entry);
        return true;
    };
    // `DetermineAdjustedIndex`.
    let adjusted = if new_index == 0 {
        prior.saturating_sub(1)
    } else {
        prior + 1
    };
    children.insert(adjusted.min(children.len()), entry);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(count: u128) -> Vec<ItemId> {
        (1..=count)
            .map(|n| ItemId::from_uuid(Uuid::from_u128(n)))
            .collect()
    }

    /// The order after moving `entry` (1-based) to `index`, as numbers.
    fn after(entry: usize, index: i32) -> Vec<u128> {
        let all = ids(4);
        let mut children = all.clone();
        moved(&mut children, &all, all[entry - 1], index);
        children.iter().map(|id| id.as_uuid().as_u128()).collect()
    }

    #[test]
    fn moves_like_jellyfin_without_hidden_items() {
        assert_eq!(after(1, 2), [2, 3, 1, 4]);
        assert_eq!(after(4, 1), [1, 4, 2, 3]);
        assert_eq!(after(2, 0), [2, 1, 3, 4]);
        assert_eq!(after(1, 1), [2, 1, 3, 4]);
        assert_eq!(after(2, 3), [1, 3, 4, 2], "the last position");
        assert_eq!(after(2, 2), [1, 3, 2, 4]);
        assert_eq!(after(3, 2), [1, 2, 3, 4], "already there");
        assert_eq!(after(2, 9), [1, 3, 4, 2], "past the end: last");
        assert_eq!(after(3, -1), [3, 1, 2, 4], "negative: first");
    }

    #[test]
    fn hidden_items_keep_their_places() {
        let all = ids(4);
        let visible = [all[0], all[2], all[3]];
        let mut children = all.clone();
        assert!(moved(&mut children, &visible, all[3], 1));
        assert_eq!(
            children,
            [all[0], all[3], all[1], all[2]],
            "after the first visible one"
        );
        let mut hidden_first = vec![all[1], all[0], all[2]];
        let visible = [all[0], all[2]];
        assert!(moved(&mut hidden_first, &visible, all[2], 0));
        assert_eq!(
            hidden_first,
            [all[2], all[1], all[0]],
            "before the hidden one, as Jellyfin"
        );
        let unknown = ItemId::from_uuid(Uuid::from_u128(99));
        assert!(
            !moved(&mut children, &visible, unknown, 0),
            "not in the playlist"
        );
    }
}
