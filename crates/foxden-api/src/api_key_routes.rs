//! `ApiKeyController` (`Jellyfin.Api/Controllers/ApiKeyController.cs`,
//! `RequiresElevation`): server API keys.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_model::generated::objects::AuthenticationInfo;
use foxden_model::generated::objects::AuthenticationInfoQueryResult;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;

/// The Auth key routes.
pub const API_KEY_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Auth/Keys",
        endpoint: |filter| routing::on(filter, keys),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Auth/Keys",
        endpoint: |filter| routing::on(filter, create_key),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Auth/Keys/{key}",
        endpoint: |filter| routing::on(filter, revoke_key),
    },
];

/// The key name column's limit (Jellyfin's `MaxLength(64)`, which its
/// SQLite never enforced): longer names are cut instead of failing.
const NAME_LENGTH: usize = 64;

/// `GET /Auth/Keys`: `AuthenticationManager.GetApiKeys` fills only
/// `AppName`, `AccessToken`, `DateCreated` and empty `DeviceId`,
/// `DeviceName`, `AppVersion`; the rest keep their defaults (`Id` 0,
/// `DateLastActivity` 0001-01-01, `IsActive` false, the empty user id).
async fn keys(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let records = state.database.api_keys().list().await?;
    let items: Vec<AuthenticationInfo> = records
        .into_iter()
        .map(|record| AuthenticationInfo {
            access_token: Some(record.access_token),
            app_name: Some(record.name),
            app_version: Some(String::new()),
            date_created: record.date_created.into(),
            device_id: Some(String::new()),
            device_name: Some(String::new()),
            ..AuthenticationInfo::default()
        })
        .collect();
    negotiation.json(&AuthenticationInfoQueryResult {
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
        start_index: 0,
    })
}

/// `POST /Auth/Keys?app=`: a new key (a GUID in "N" format). 204.
async fn create_key(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let app = query.required("app")?;
    let name = app
        .char_indices()
        .nth(NAME_LENGTH)
        .map_or(app, |(end, _)| &app[..end]);
    let token = Uuid::new_v4().simple().to_string();
    state.database.api_keys().create(name, &token).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Auth/Keys/{key}`: deletes the key with this token, if any,
/// and closes the sockets it opened. 204.
async fn revoke_key(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> Result<Response, ApiError> {
    state.database.api_keys().delete(&key).await?;
    state.session_sockets.close_token(&key);
    Ok(StatusCode::NO_CONTENT.into_response())
}
