//! `UserController` (`Jellyfin.Api/Controllers/UserController.cs`): logging
//! in. P4.5c adds the user management routes.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::on;
use chrono::Local;
use chrono::Utc;
use jf_auth::LoginContext;
use jf_auth::LoginError;
use jf_core::PermissionKind;
use jf_db::UserDetails;
use jf_model::generated::objects::AuthenticateUserByName;
use jf_model::generated::objects::AuthenticationResult;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::ClientOrigin;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::RequestAuth;
use crate::SessionActivity;
use crate::user_dto;

/// The User routes.
pub const USER_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::POST,
    path: "/Users/AuthenticateByName",
    endpoint: |filter| on(filter, authenticate_by_name),
}];

/// The client fields of the request's authorization (`AuthenticationRequest`
/// App, AppVersion, DeviceId, DeviceName), each required non-empty
/// (`ArgumentException.ThrowIfNullOrEmpty` → 400).
struct ClientFields {
    app: String,
    app_version: String,
    device_id: String,
    device_name: String,
}

impl ClientFields {
    fn of(auth: &RequestAuth) -> Result<Self, ApiError> {
        let required = |value: &Option<String>| {
            value
                .clone()
                .filter(|value| !value.is_empty())
                .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))
        };
        Ok(Self {
            app: required(&auth.info.client)?,
            device_id: required(&auth.info.device_id)?,
            device_name: required(&auth.info.device)?,
            app_version: required(&auth.info.version)?,
        })
    }
}

/// `POST /Users/AuthenticateByName` (anonymous): checks the password, then
/// opens a session as `SessionManager.AuthenticateNewSession` does.
async fn authenticate_by_name(
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<AuthenticateUserByName>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let client = ClientFields::of(&auth)?;
    let remote_ip = origin.remote_ip.to_canonical();
    let now = Utc::now();
    let context = LoginContext {
        is_local: state.is_in_local_network(remote_ip),
        now,
        local_now: Local::now().naive_local(),
    };
    let user = jf_auth::authenticate_by_name(
        &state.database,
        request.username.as_deref().unwrap_or_default(),
        request.pw.as_deref().unwrap_or_default(),
        context,
    )
    .await
    .map_err(login_error)?;
    check_session_limits(&state, &user, &client.device_id)?;
    let token = new_token(&state, user.id, &client).await?;
    let session = state.sessions.log_activity(&SessionActivity {
        app_name: &client.app,
        app_version: &client.app_version,
        device_id: &client.device_id,
        device_name: &client.device_name,
        remote_end_point: &remote_ip.to_string(),
        user_id: user.id,
        user_name: &user.username,
        server_id: &state.identity.id,
        now,
    });
    negotiation.json(&AuthenticationResult {
        access_token: Some(token),
        server_id: Some(state.identity.id.clone()),
        session_info: Some(session),
        user: Some(user_dto(&user, &state.config.server(), &state.identity.id)),
    })
}

/// Jellyfin's exception for each failure: `ArgumentException` 400,
/// `AuthenticationException` 401, `SecurityException` 403.
fn login_error(error: LoginError) -> ApiError {
    match error {
        LoginError::BlankUsername => ApiError::Exception(StatusCode::BAD_REQUEST),
        LoginError::InvalidCredentials => ApiError::Exception(StatusCode::UNAUTHORIZED),
        LoginError::Disabled(_) | LoginError::RemoteAccessDenied | LoginError::OutsideSchedule => {
            ApiError::Exception(StatusCode::FORBIDDEN)
        }
        LoginError::StoredHash(_) | LoginError::Task(_) | LoginError::Database(_) => {
            ApiError::Internal(format!("login: {error}"))
        }
    }
}

/// `DeviceManager.CanAccessDevice` and `MaxActiveSessions` (403 each). No
/// client has reported capabilities yet, so every device supports a
/// persistent identifier (capabilities arrive in P4.6).
fn check_session_limits(
    state: &AppState,
    user: &UserDetails,
    device_id: &str,
) -> Result<(), ApiError> {
    let forbidden = ApiError::Exception(StatusCode::FORBIDDEN);
    let device_allowed = user.has_permission(PermissionKind::EnableAllDevices)
        || user.has_permission(PermissionKind::IsAdministrator)
        || user
            .preference("EnabledDevices")
            .iter()
            .any(|enabled| enabled.to_uppercase() == device_id.to_uppercase());
    if !device_allowed {
        return Err(forbidden);
    }
    let limit = user.max_active_sessions;
    if limit >= 1 && state.sessions.count_for_user(user.id) >= usize::try_from(limit).unwrap_or(0) {
        return Err(forbidden);
    }
    Ok(())
}

/// `GetAuthorizationToken`: logs out the user's devices with this device id
/// (ending every session on that device), then stores a new device with a
/// new token (a GUID in "N" format).
///
/// A device id longer than its column is clipped, so its old sessions are
/// then looked up by the clipped id.
async fn new_token(
    state: &AppState,
    user_id: Uuid,
    client: &ClientFields,
) -> Result<String, ApiError> {
    let devices = state.database.devices();
    if devices
        .delete_for_user_device(user_id, clip(&client.device_id, 256))
        .await?
        > 0
    {
        state.sessions.end_device_sessions(&client.device_id);
    }
    let token = Uuid::new_v4().simple().to_string();
    devices
        .create(&jf_db::NewDevice {
            user_id,
            access_token: &token,
            app_name: clip(&client.app, 64),
            app_version: clip(&client.app_version, 32),
            device_name: clip(&client.device_name, 64),
            device_id: clip(&client.device_id, 256),
        })
        .await?;
    Ok(token)
}

/// The first `max` characters: the device columns' limits (Jellyfin's
/// SQLite never enforced its `MaxLength`, so longer values are kept short
/// here instead of failing the login; the session keeps the full value).
fn clip(text: &str, max: usize) -> &str {
    text.char_indices()
        .nth(max)
        .map_or(text, |(end, _)| &text[..end])
}
