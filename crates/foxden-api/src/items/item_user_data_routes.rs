//! `ItemsController`'s item user data actions: reading and updating one
//! user's play state, favourite and rating for an item.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_core::UserItemData;
use foxden_core::UserRating;
use foxden_db::UserDetails;
use foxden_model::generated::objects::UpdateUserItemDataDto;
use serde::Deserialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::UserDataBatch;
use crate::dto::user_data_batch;
use crate::events::server_event::UserDataReason;
use crate::events::server_events;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

/// The item user data routes.
pub const ITEM_USER_DATA_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/UserItems/{itemId}/UserData",
        endpoint: |filter| routing::on(filter, get_user_data),
    },
    ApiRoute {
        method: Method::POST,
        path: "/UserItems/{itemId}/UserData",
        endpoint: |filter| routing::on(filter, update_user_data),
    },
];

/// The obsolete `/Users/{userId}/...` forms, left out of the spec and
/// still served.
pub const HIDDEN_ITEM_USER_DATA_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}/Items/{itemId}/UserData",
        endpoint: |filter| routing::on(filter, get_user_data_by_user),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Items/{itemId}/UserData",
        endpoint: |filter| routing::on(filter, update_user_data_by_user),
    },
];

/// The route values of the obsolete forms.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserItemPath {
    user_id: String,
    item_id: String,
}

/// What the request is about: who asks, for whom, and which item.
struct Target<'a> {
    authorized: &'a Authorized<DefaultPolicy>,
    negotiation: &'a Negotiation,
    user_id: Option<Uuid>,
    item_id: Uuid,
}

/// `GET /UserItems/{itemId}/UserData` (`GetItemUserData`).
async fn get_user_data(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let target = Target {
        authorized: &authorized,
        negotiation: &negotiation,
        user_id: items_request::optional_guid(&params, "userId")?,
        item_id: user_checks::route_guid("itemId", &item_id)?,
    };
    respond(&state, &target, None).await
}

/// `GET /Users/{userId}/Items/{itemId}/UserData` (obsolete).
async fn get_user_data_by_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(path): Path<UserItemPath>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let target = Target {
        authorized: &authorized,
        negotiation: &negotiation,
        user_id: Some(user_checks::route_guid("userId", &path.user_id)?),
        item_id: user_checks::route_guid("itemId", &path.item_id)?,
    };
    respond(&state, &target, None).await
}

/// `POST /UserItems/{itemId}/UserData` (`UpdateItemUserData`).
async fn update_user_data(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
    body: Result<JsonBody<UpdateUserItemDataDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(update) = body.map_err(|rejection| rejection.for_parameter("userDataDto"))?;
    let target = Target {
        authorized: &authorized,
        negotiation: &negotiation,
        user_id: items_request::optional_guid(&params, "userId")?,
        item_id: user_checks::route_guid("itemId", &item_id)?,
    };
    respond(&state, &target, Some(&update)).await
}

/// `POST /Users/{userId}/Items/{itemId}/UserData` (obsolete).
async fn update_user_data_by_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(path): Path<UserItemPath>,
    negotiation: Negotiation,
    body: Result<JsonBody<UpdateUserItemDataDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(update) = body.map_err(|rejection| rejection.for_parameter("userDataDto"))?;
    let target = Target {
        authorized: &authorized,
        negotiation: &negotiation,
        user_id: Some(user_checks::route_guid("userId", &path.user_id)?),
        item_id: user_checks::route_guid("itemId", &path.item_id)?,
    };
    respond(&state, &target, Some(&update)).await
}

/// The checks both actions share, the update if there is one, then the
/// item's user data.
async fn respond(
    state: &AppState,
    target: &Target<'_>,
    update: Option<&UpdateUserItemDataDto>,
) -> Result<Response, ApiError> {
    let info = &target.authorized.auth.info;
    let user_id = user_checks::request_user_id(info, target.user_id)?;
    let Some(user) = find_user(state, user_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    if !user_checks::can_update_user(info, &user) {
        let text = if update.is_some() {
            "User is not allowed to update this item user data."
        } else {
            "User is not allowed to view this item user data."
        };
        return user_checks::status_text(target.negotiation, StatusCode::FORBIDDEN, text);
    }
    let item_id = ItemId::from_uuid(target.item_id);
    let Some(item) = item_list::visible_item(state, &user, item_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    if let Some(update) = update {
        let _turn = state.user_data_changes.turn(user.id).await;
        let mut data = user_data_batch::stored_user_data(state, &user, &item).await?;
        apply_update(&mut data, update)?;
        state.database.user_data().save(user.id, &data).await?;
        server_events::user_data_saved(
            state,
            user.id,
            std::slice::from_ref(&item),
            UserDataReason::UpdateUserData,
        );
    }
    // `GetUserDataDto(item, user)`: no item DTO, so no recursive count.
    let items = std::slice::from_ref(&item);
    let batch = UserDataBatch::load(state, &user, items, &DtoOptions::default()).await?;
    let (dto, _) = batch.user_data(&item, false);
    target.negotiation.json(&dto)
}

/// `IUserManager.GetUserById`: no user for the empty id (an API key that
/// names none).
async fn find_user(state: &AppState, id: Uuid) -> Result<Option<UserDetails>, ApiError> {
    if id.is_nil() {
        return Ok(None);
    }
    user_checks::find_user(state, id).await
}

/// `UserDataManager.SaveUserData(user, item, UpdateUserItemDataDto)`: each
/// value sent replaces the stored one; a like sets the rating to 10 or 1,
/// and a rating sent with it wins.
///
/// # Errors
/// A rating outside 0 to 10 (`ArgumentOutOfRangeException`, 400).
fn apply_update(data: &mut UserItemData, update: &UpdateUserItemDataDto) -> Result<(), ApiError> {
    if let Some(ticks) = update.playback_position_ticks {
        data.playback_position_ticks = ticks;
    }
    if let Some(count) = update.play_count {
        data.play_count = count;
    }
    if let Some(favorite) = update.is_favorite {
        data.is_favorite = favorite;
    }
    if let Some(likes) = update.likes {
        data.set_likes(Some(likes));
    }
    if let Some(played) = update.played {
        data.played = played;
    }
    if let Some(date) = update.last_played_date {
        data.last_played_date = Some(date.into_datetime());
    }
    if let Some(rating) = update.rating {
        let rating = UserRating::try_new(rating)
            .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))?;
        data.rating = Some(rating);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(json: &str) -> UpdateUserItemDataDto {
        serde_json::from_str(json).expect("a valid body")
    }

    #[test]
    fn sent_values_replace_stored_ones() {
        let mut data = UserItemData::new("key".to_owned());
        data.play_count = 4;
        data.is_favorite = true;
        apply_update(
            &mut data,
            &update(r#"{"Played":true,"PlaybackPositionTicks":99,"LastPlayedDate":"2024-01-02T03:04:05Z"}"#),
        )
        .expect("valid");
        assert!(data.played, "played");
        assert_eq!(data.playback_position_ticks, 99);
        assert_eq!(data.play_count, 4, "not sent, kept");
        assert!(data.is_favorite, "not sent, kept");
        assert!(data.last_played_date.is_some(), "date set");
    }

    #[test]
    fn likes_set_the_rating_and_a_rating_wins() {
        let mut data = UserItemData::new("key".to_owned());
        apply_update(&mut data, &update(r#"{"Likes":false}"#)).expect("valid");
        assert_eq!(data.rating.map(UserRating::value), Some(1.0));
        apply_update(&mut data, &update(r#"{"Likes":true,"Rating":3}"#)).expect("valid");
        assert_eq!(data.rating.map(UserRating::value), Some(3.0));
        assert_eq!(data.likes(), Some(false), "derived from the rating");
        apply_update(&mut data, &update(r#"{"Likes":null}"#)).expect("valid");
        assert_eq!(
            data.rating.map(UserRating::value),
            Some(3.0),
            "null keeps it"
        );
        assert!(
            apply_update(&mut data, &update(r#"{"Rating":11}"#)).is_err(),
            "out of range"
        );
    }
}
