//! `/foxden/Users/{userId}/Items/.../Hidden` (our extension, ADR 0026, PLAN
//! P14.2b): a user drops a series or video from Continue Watching
//! (`/UserItems/Resume`) and Next Up (`/Shows/NextUp`) until playback of
//! it, or of one of the series' episodes, starts again. An episode or a
//! season stands for its series. The user themselves or an administrator
//! may change the list; with the extension switched off every route is
//! 404 and the lists are as in Jellyfin.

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
use foxden_db::UserDetails;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use schemars::JsonSchema;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::foxden_openapi;
use crate::foxden_openapi::Access;
use crate::foxden_openapi::AnswerDoc;
use crate::foxden_openapi::FoxdenDoc;
use crate::item_list;
use crate::user_checks;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const HIDDEN_ITEM_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Items/Hidden",
        summary: "The items the user hid from Continue Watching.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(
                200,
                "The hidden items.",
                foxden_openapi::schema::<Vec<HiddenItemDto>>,
            ),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user, or the extension is switched off."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Items/{itemId}/Hidden",
        summary: "Hides an item from the user's Continue Watching.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Hidden."),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(
                404,
                "No such user or item, or the extension is switched off.",
            ),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Items/{itemId}/Hidden",
        summary: "Shows a hidden item in the user's Continue Watching again.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Shown again."),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(
                404,
                "No such user or item, or the extension is switched off.",
            ),
        ],
    },
];

/// The hidden item routes.
pub const HIDDEN_ITEM_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Items/Hidden",
        endpoint: |filter| routing::on(filter, list_hidden),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Items/{itemId}/Hidden",
        endpoint: |filter| routing::on(filter, hide),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Items/{itemId}/Hidden",
        endpoint: |filter| routing::on(filter, unhide),
    },
];

/// One hidden item on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct HiddenItemDto {
    item_id: JfGuid,
    hidden_date: JfDateTime,
}

/// `GET /foxden/Users/{userId}/Items/Hidden`: the user's hidden items,
/// latest first.
async fn list_hidden(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let hidden = state.database.hidden_resume_items().hidden(user.id).await?;
    let list: Vec<HiddenItemDto> = hidden
        .into_iter()
        .map(|item| HiddenItemDto {
            item_id: JfGuid::from(item.item_id.as_uuid()),
            hidden_date: JfDateTime::from(item.hidden_at),
        })
        .collect();
    negotiation.json(&list)
}

/// `POST /foxden/Users/{userId}/Items/{itemId}/Hidden` (204): a series or a
/// playable item; other folders are 400.
async fn hide(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, item_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let item = hidden_item(&state, &user, &item_id).await?;
    state
        .database
        .hidden_resume_items()
        .hide(user.id, item)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /foxden/Users/{userId}/Items/{itemId}/Hidden` (204, hidden or not).
async fn unhide(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, item_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let item = hidden_item(&state, &user, &item_id).await?;
    state
        .database
        .hidden_resume_items()
        .unhide(user.id, &[item])
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The route's user, when the extension is on (404 otherwise or for an
/// unknown user) and the caller is that user or an administrator (403).
async fn allowed_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    raw: &str,
) -> Result<UserDetails, ApiError> {
    if !state.config.extensions().hidden_resume_items {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let id = user_checks::route_guid("userId", raw)?;
    let user = user_checks::find_user(state, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    let info = &authorized.auth.info;
    if user_checks::principal_user_id(info) != user.id && !user_checks::is_admin(info) {
        return Err(ApiError::Status(StatusCode::FORBIDDEN));
    }
    Ok(user)
}

/// The id to store for the route's item, which the user must see (404):
/// an episode's or season's series, a series or playable item itself;
/// other folders are 400.
async fn hidden_item(state: &AppState, user: &UserDetails, raw: &str) -> Result<ItemId, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw)?);
    let item = item_list::visible_item(state, user, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    stored_id(&item).ok_or(ApiError::Status(StatusCode::BAD_REQUEST))
}

/// What hiding `item` stores.
fn stored_id(item: &Item) -> Option<ItemId> {
    match item.kind {
        ItemKind::Episode | ItemKind::Season => item.links.series_id,
        ItemKind::Series => Some(item.id),
        _ if !item.is_folder => Some(item.id),
        _ => None,
    }
}
