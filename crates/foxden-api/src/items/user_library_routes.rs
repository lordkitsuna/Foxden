//! `UserLibraryController` (`Jellyfin.Api/Controllers/UserLibraryController.cs`)
//! without Latest: one item, the user's root folder, intros, local
//! trailers, special features, favourites and likes. Each action also
//! answers on its obsolete `/Users/{userId}/...` path.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use axum::routing::MethodFilter;
use axum::routing::MethodRouter;
use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::UserItemData;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::UserItemDataDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::UserDataBatch;
use crate::UserItemTarget;
use crate::dto::user_data_batch;
use crate::events::server_event::UserDataReason;
use crate::events::server_events;
use crate::items::item_list;
use crate::rustpiped::remote_detail;
use crate::users::user_checks;

/// The user library routes in the spec.
pub const USER_LIBRARY_ROUTES: &[ApiRoute] = &[
    route(Method::GET, "/Items/{itemId}", Action::Item),
    route(Method::GET, "/Items/Root", Action::Root),
    route(Method::GET, "/Items/{itemId}/Intros", Action::Intros),
    route(
        Method::GET,
        "/Items/{itemId}/LocalTrailers",
        Action::LocalTrailers,
    ),
    route(
        Method::GET,
        "/Items/{itemId}/SpecialFeatures",
        Action::SpecialFeatures,
    ),
    route(
        Method::POST,
        "/UserFavoriteItems/{itemId}",
        Action::Favorite,
    ),
    route(
        Method::DELETE,
        "/UserFavoriteItems/{itemId}",
        Action::Unfavorite,
    ),
    route(Method::POST, "/UserItems/{itemId}/Rating", Action::Rate),
    route(Method::DELETE, "/UserItems/{itemId}/Rating", Action::Unrate),
];

/// The obsolete forms, left out of the spec and still served.
pub const HIDDEN_USER_LIBRARY_ROUTES: &[ApiRoute] = &[
    route(Method::GET, "/Users/{userId}/Items/{itemId}", Action::Item),
    route(Method::GET, "/Users/{userId}/Items/Root", Action::Root),
    route(
        Method::GET,
        "/Users/{userId}/Items/{itemId}/Intros",
        Action::Intros,
    ),
    route(
        Method::GET,
        "/Users/{userId}/Items/{itemId}/LocalTrailers",
        Action::LocalTrailers,
    ),
    route(
        Method::GET,
        "/Users/{userId}/Items/{itemId}/SpecialFeatures",
        Action::SpecialFeatures,
    ),
    route(
        Method::POST,
        "/Users/{userId}/FavoriteItems/{itemId}",
        Action::Favorite,
    ),
    route(
        Method::DELETE,
        "/Users/{userId}/FavoriteItems/{itemId}",
        Action::Unfavorite,
    ),
    route(
        Method::POST,
        "/Users/{userId}/Items/{itemId}/Rating",
        Action::Rate,
    ),
    route(
        Method::DELETE,
        "/Users/{userId}/Items/{itemId}/Rating",
        Action::Unrate,
    ),
];

/// What a route does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Item,
    Root,
    Intros,
    LocalTrailers,
    SpecialFeatures,
    Favorite,
    Unfavorite,
    Rate,
    Unrate,
}

const fn route(method: Method, path: &'static str, action: Action) -> ApiRoute {
    let endpoint: fn(MethodFilter) -> MethodRouter<AppState> = match action {
        Action::Item => |filter| routing::on(filter, get_item),
        Action::Root => |filter| routing::on(filter, get_root_folder),
        Action::Intros => |filter| routing::on(filter, get_intros),
        Action::LocalTrailers => |filter| routing::on(filter, get_local_trailers),
        Action::SpecialFeatures => |filter| routing::on(filter, get_special_features),
        Action::Favorite => |filter| routing::on(filter, mark_favorite),
        Action::Unfavorite => |filter| routing::on(filter, unmark_favorite),
        Action::Rate => |filter| routing::on(filter, update_rating),
        Action::Unrate => |filter| routing::on(filter, delete_rating),
    };
    ApiRoute {
        method,
        path,
        endpoint,
    }
}

/// `GET /Items/{itemId}` (`GetItem`): the item with every field.
async fn get_item(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let (user, item) = user_and_item_or_view(&state, &authorized, target).await?;
    let item = remote_detail::refresh_on_open(&state, user.id, item).await;
    let dto = full_dtos(&state, &authorized, &user, &[item]).await?.pop();
    negotiation.json(&dto)
}

/// `GET /Items/Root` (`GetRootFolder`): the user's root folder.
async fn get_root_folder(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user = target_user(&state, &authorized, target).await?;
    let root = user_root(&state).await?;
    let dto = full_dtos(&state, &authorized, &user, &[root]).await?.pop();
    negotiation.json(&dto)
}

/// `GET /Items/{itemId}/Intros` (`GetIntros`): Jellyfin has no intro
/// providers of its own (plugins add them), so none.
async fn get_intros(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    user_and_item_or_view(&state, &authorized, target).await?;
    negotiation.json(&BaseItemDtoQueryResult::default())
}

/// `GET /Items/{itemId}/LocalTrailers` (`GetLocalTrailers`): trailer
/// extras by sort name; for items that have trailers (`IHasTrailers`)
/// only those the user may see.
async fn get_local_trailers(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let (user, item) = user_and_item_or_view(&state, &authorized, target).await?;
    let mut trailers: Vec<Item> = state.database.items().extras(item.id).await?;
    trailers.retain(|extra| extra.extra_type == Some(ExtraType::Trailer));
    let has_trailers = matches!(
        item.kind,
        ItemKind::Movie | ItemKind::Series | ItemKind::Episode | ItemKind::BoxSet
    );
    if has_trailers && !trailers.is_empty() {
        let visible = visible_ids(&state, &user, &trailers).await?;
        trailers.retain(|trailer| visible.contains(&trailer.id));
    }
    let dtos = full_dtos(&state, &authorized, &user, &trailers).await?;
    negotiation.json(&dtos)
}

/// `GET /Items/{itemId}/SpecialFeatures` (`GetSpecialFeatures`): extras
/// of the display kinds, by sort name.
async fn get_special_features(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let (user, item) = user_and_item_or_view(&state, &authorized, target).await?;
    let mut extras = state.database.items().extras(item.id).await?;
    extras.retain(|extra| extra.extra_type.is_some_and(ExtraType::is_special_feature));
    let dtos = full_dtos(&state, &authorized, &user, &extras).await?;
    negotiation.json(&dtos)
}

/// `POST /UserFavoriteItems/{itemId}` (`MarkFavoriteItem`).
async fn mark_favorite(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let dto = update(&state, &authorized, target, |data| data.is_favorite = true).await?;
    negotiation.json(&dto)
}

/// `DELETE /UserFavoriteItems/{itemId}` (`UnmarkFavoriteItem`).
async fn unmark_favorite(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let dto = update(&state, &authorized, target, |data| data.is_favorite = false).await?;
    negotiation.json(&dto)
}

/// `POST /UserItems/{itemId}/Rating?likes=` (`UpdateUserItemRating`): a
/// like (rating 10), a dislike (1), or no `likes` to clear the rating.
async fn update_rating(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let likes = params.optional_bool("likes")?;
    let dto = update(&state, &authorized, target, |data| data.set_likes(likes)).await?;
    negotiation.json(&dto)
}

/// `DELETE /UserItems/{itemId}/Rating` (`DeleteUserItemRating`).
async fn delete_rating(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let dto = update(&state, &authorized, target, |data| data.set_likes(None)).await?;
    negotiation.json(&dto)
}

/// Changes the user's data for the item and returns it.
async fn update(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    target: UserItemTarget,
    change: impl FnOnce(&mut UserItemData),
) -> Result<UserItemDataDto, ApiError> {
    let (user, item) = user_and_item(state, authorized, target).await?;
    let mut data = user_data_batch::stored_user_data(state, &user, &item).await?;
    change(&mut data);
    state.database.user_data().save(user.id, &data).await?;
    let items = std::slice::from_ref(&item);
    server_events::user_data_saved(state, user.id, items, UserDataReason::UpdateUserRating);
    let batch = UserDataBatch::load(state, &user, items, &DtoOptions::default()).await?;
    Ok(batch.user_data(&item, false).0)
}

/// The user (`GetUserId`, then 404 for none) and the item: the user's
/// root folder for the empty id, else the item if the user may see it
/// (404 otherwise).
async fn user_and_item(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    target: UserItemTarget,
) -> Result<(UserDetails, Item), ApiError> {
    let user = target_user(state, authorized, target).await?;
    let item_id = target.item_id.unwrap_or_else(Uuid::nil);
    let item = if item_id.is_nil() {
        user_root(state).await?
    } else {
        item_list::visible_item(state, &user, ItemId::from_uuid(item_id))
            .await?
            .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?
    };
    Ok((user, item))
}

/// `user_and_item`, where the item may also be the user's playlists view:
/// for the routes that only read it.
async fn user_and_item_or_view(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    target: UserItemTarget,
) -> Result<(UserDetails, Item), ApiError> {
    let user = target_user(state, authorized, target).await?;
    let item_id = target.item_id.unwrap_or_else(Uuid::nil);
    let item = if item_id.is_nil() {
        user_root(state).await?
    } else {
        item_list::visible_item_or_view(state, &user, ItemId::from_uuid(item_id))
            .await?
            .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?
    };
    Ok((user, item))
}

/// The requested user, or 404 (an API key naming none has no user).
///
/// # Errors
/// Another user without administrator rights (403), no or an unknown
/// user (404), or the query fails.
pub(crate) async fn target_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    target: UserItemTarget,
) -> Result<UserDetails, ApiError> {
    let id = user_checks::request_user_id(&authorized.auth.info, target.user_id)?;
    if id.is_nil() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    user_checks::find_user(state, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// The user root folder; 404 before any library was scanned.
async fn user_root(state: &AppState) -> Result<Item, ApiError> {
    item_list::root(state, ItemKind::UserRootFolder)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// DTOs with every field (`new DtoOptions().AddClientFields(User)`).
async fn full_dtos(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    user: &UserDetails,
    items: &[Item],
) -> Result<Vec<BaseItemDto>, ApiError> {
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    item_list::item_dtos(state, items, &options, Some(user)).await
}

/// Which of `items` the user may see.
async fn visible_ids(
    state: &AppState,
    user: &UserDetails,
    items: &[Item],
) -> Result<Vec<ItemId>, ApiError> {
    let query = ItemQuery {
        ids: items.iter().map(|item| item.id).collect(),
        restrictions: Some(ContentRestrictions::for_user(user)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let page = state.database.items().query(&query).await?;
    Ok(page.items.iter().map(|item| item.id).collect())
}
