//! `LibraryController.DeleteItem` and `DeleteItems`: deleting collections
//! and playlists (`item_deletion`), for users allowed to delete them
//! (`CanDelete`) and API keys. Media are never deleted (ADR 0070): every
//! other item answers as a refused delete does (401).

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::PermissionKind;
use foxden_db::UserDetails;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::QueryParams;
use crate::items::item_access;
use crate::items::item_list;
use crate::items::items_request;
use crate::library::item_deletion;
use crate::users::user_checks;

/// The deletion routes.
pub const ITEM_DELETE_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::DELETE, "/Items/{itemId}", |filter| {
        routing::on(filter, delete_item)
    }),
    ApiRoute::new(Method::DELETE, "/Items", |filter| {
        routing::on(filter, delete_items)
    }),
];

/// What `CanDelete` refusals answer (401 with Jellyfin's text).
fn refused() -> Response {
    (StatusCode::UNAUTHORIZED, "Unauthorized access").into_response()
}

/// `DELETE /Items/{itemId}` (`DeleteItem`): 204; 404 for an item the
/// caller cannot see (or a token whose user is gone), 401 when they may
/// not delete it.
async fn delete_item(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let user = caller(&state, info.user_id).await?;
    if user.is_none() && !info.is_api_key {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    if item_id.is_nil() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let item = item_list::item_or_root(&state, user.as_ref(), item_id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    if !may_delete(&state, &item, user.as_ref()).await? {
        return Ok(refused());
    }
    item_deletion::delete_item(&state, &item).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Items?ids=` (`DeleteItems`): each in turn, as Jellyfin
/// does: an unknown one answers 404 and one the user may not delete 401,
/// the ones before it already deleted. 204.
async fn delete_items(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let user = if info.is_api_key {
        None
    } else {
        let user = caller(&state, info.user_id).await?;
        if user.is_none() {
            return Ok(refused());
        }
        user
    };
    for id in items_request::guids(&params, "ids") {
        let id = id.as_uuid();
        let item = if id.is_nil() {
            None
        } else {
            item_list::item_or_root(&state, user.as_ref(), id).await?
        };
        let Some(item) = item else {
            return Err(ApiError::Status(StatusCode::NOT_FOUND));
        };
        if !may_delete(&state, &item, user.as_ref()).await? {
            return Ok(refused());
        }
        item_deletion::delete_item(&state, &item).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `CanDelete(user)`: a playlist only by its owner or an administrator
/// (`Playlist.CanDelete`), anything else as `item_access::can_delete`
/// (a collection by an administrator or with collection management,
/// media never).
async fn may_delete(
    state: &AppState,
    item: &Item,
    user: Option<&UserDetails>,
) -> Result<bool, ApiError> {
    let Some(user) = user.filter(|_| item.kind == ItemKind::Playlist) else {
        return Ok(item_access::can_delete(item, user));
    };
    if user.has_permission(PermissionKind::IsAdministrator) {
        return Ok(true);
    }
    let access = state.database.playlist_access().get(item.id).await?;
    Ok(access.is_some_and(|access| access.owner_user_id == user.id))
}

/// The calling user, if the token has one that still exists.
async fn caller(state: &AppState, user_id: Option<Uuid>) -> Result<Option<UserDetails>, ApiError> {
    match user_id.filter(|id| !id.is_nil()) {
        Some(id) => user_checks::find_user(state, id).await,
        None => Ok(None),
    }
}
