//! The `SessionController` routes that act on a session rather than list
//! or set it up: "now viewing" (`ReportViewing`); remote control commands
//! join in P14.2a3.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use jf_core::ItemId;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::QueryParams;
use crate::item_list;
use crate::session_activity;
use crate::session_playback;

/// The session control routes.
pub const SESSION_CONTROL_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::POST,
    path: "/Sessions/Viewing",
    endpoint: |filter| routing::on(filter, report_viewing),
}];

/// `POST /Sessions/Viewing?sessionId=&itemId=` (`ReportViewing`): the
/// session (the caller's when none is named) shows the item as
/// `NowViewingItem`. `itemId` is required (400); one that is no id or
/// names no item is 400 (Jellyfin: 500 for a malformed id); an unknown
/// session is 404.
async fn report_viewing(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let item_id = params.required("itemId")?;
    let session_id = match params.get("sessionId").filter(|id| !id.is_empty()) {
        Some(id) => id.to_owned(),
        None => {
            let info = &authorized.auth.info;
            let session = session_activity::current_session(&state, info, origin.remote_ip).await?;
            session.id.unwrap_or_default()
        }
    };
    let id = Uuid::parse_str(item_id).map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))?;
    let item = item_list::item(&state, ItemId::from_uuid(id))
        .await?
        .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?;
    let viewing = session_playback::item_info(&state, &item, None).await?;
    state
        .sessions
        .update(&session_id, |session| {
            session.now_viewing_item = Some(viewing)
        })
        .map_err(|_| ApiError::Exception(StatusCode::NOT_FOUND))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
