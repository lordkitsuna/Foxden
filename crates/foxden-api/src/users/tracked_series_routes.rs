//! `/foxden/Users/{userId}/Items/{itemId}/Tracked` (our extension, ADR
//! 0083): the channels of a user's own libraries (their rustpiped
//! subscriptions, a series per channel) stay out of the home screen's
//! Next Up until the user tracks them. An episode or a season stands for
//! its series. The user themselves or an administrator may change it.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use schemars::JsonSchema;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::items::item_list;
use crate::users::user_checks;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const TRACKED_SERIES_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Items/{itemId}/Tracked",
        summary: "Whether the item's channel can be tracked for the home Next Up, and is.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The tracking.", foxden_openapi::schema::<TrackingDto>),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user or item."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Items/{itemId}/Tracked",
        summary: "Tracks the item's channel: its next video may appear in the home Next Up.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Tracked."),
            AnswerDoc::status(400, "Not a series of the user's own libraries, or in one."),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user or item."),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Items/{itemId}/Tracked",
        summary: "Stops tracking the item's channel (tracked or not).",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Not tracked."),
            AnswerDoc::status(400, "Not a series of the user's own libraries, or in one."),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user or item."),
        ],
    },
];

/// The tracking routes.
pub const TRACKED_SERIES_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Items/{itemId}/Tracked",
        endpoint: |filter| routing::on(filter, tracking),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Items/{itemId}/Tracked",
        endpoint: |filter| routing::on(filter, track),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Items/{itemId}/Tracked",
        endpoint: |filter| routing::on(filter, untrack),
    },
];

/// An item's tracking on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct TrackingDto {
    /// The item is, or is in, a series of the user's own libraries.
    trackable: bool,
    tracked: bool,
}

/// `GET /foxden/Users/{userId}/Items/{itemId}/Tracked`.
async fn tracking(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, item_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user = user_checks::self_or_admin(&state, &authorized.auth.info, &user_id).await?;
    let dto = match owned_series_of(&state, &user, &item_id).await? {
        Some(series) => TrackingDto {
            trackable: true,
            tracked: !state
                .database
                .tracked_series()
                .tracked_of(user.id, &[series])
                .await?
                .is_empty(),
        },
        None => TrackingDto {
            trackable: false,
            tracked: false,
        },
    };
    Ok(Json(dto).into_response())
}

/// `POST /foxden/Users/{userId}/Items/{itemId}/Tracked` (204).
async fn track(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, item_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user = user_checks::self_or_admin(&state, &authorized.auth.info, &user_id).await?;
    let series = owned_series_of(&state, &user, &item_id)
        .await?
        .ok_or(ApiError::Status(StatusCode::BAD_REQUEST))?;
    state
        .database
        .tracked_series()
        .track(user.id, series)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /foxden/Users/{userId}/Items/{itemId}/Tracked` (204).
async fn untrack(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, item_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user = user_checks::self_or_admin(&state, &authorized.auth.info, &user_id).await?;
    let series = owned_series_of(&state, &user, &item_id)
        .await?
        .ok_or(ApiError::Status(StatusCode::BAD_REQUEST))?;
    state
        .database
        .tracked_series()
        .untrack(user.id, series)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The series the route's item is or is in (404 when the user does not
/// see it), when it is in one of the user's own libraries.
async fn owned_series_of(
    state: &AppState,
    user: &UserDetails,
    raw: &str,
) -> Result<Option<ItemId>, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw)?);
    let item = item_list::visible_item(state, user, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    let Some(series) = series_id(&item) else {
        return Ok(None);
    };
    let owned = state.database.libraries().owned_by(user.id).await?;
    Ok(in_libraries(state, &owned, &[series]).await?.pop())
}

/// The series `item` is or is in.
fn series_id(item: &Item) -> Option<ItemId> {
    match item.kind {
        ItemKind::Episode | ItemKind::Season => item.links.series_id,
        ItemKind::Series => Some(item.id),
        _ => None,
    }
}

/// Those of `ids` under one of `libraries`, in no order.
///
/// # Errors
/// The query fails.
pub(crate) async fn in_libraries(
    state: &AppState,
    libraries: &[Library],
    ids: &[ItemId],
) -> Result<Vec<ItemId>, ApiError> {
    if libraries.is_empty() || ids.is_empty() {
        return Ok(Vec::new());
    }
    let query = ItemQuery {
        ids: ids.to_vec(),
        ancestor_ids: libraries.iter().map(|library| library.id).collect(),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query_ids(&query).await?)
}
