//! `ClientFields` and starting an authenticated session
//! (`SessionManager.AuthenticateNewSessionInternal` after the user is
//! known).

use std::net::IpAddr;

use axum::http::StatusCode;
use foxden_auth::AuthorizationInfo;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::objects::AuthenticationResult;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::SessionUser;
use crate::events::activity_entries;
use crate::events::activity_log;
use crate::events::server_event::AuthenticationEvent;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::sessions::session_activity;
use crate::sessions::session_activity::SessionClient;
use crate::sessions::session_events;
use crate::user_dto;
use crate::users::user_checks;

/// The client of an `AuthenticationRequest` (App, AppVersion, DeviceId,
/// DeviceName), each required non-empty (`ArgumentException`, 400).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientFields {
    pub app: String,
    pub app_version: String,
    pub device_id: String,
    pub device_name: String,
}

impl ClientFields {
    /// The fields of a request's authorization.
    ///
    /// # Errors
    /// A field is missing or empty.
    pub fn of(info: &AuthorizationInfo) -> Result<Self, ApiError> {
        let required = |value: &Option<String>| {
            value
                .clone()
                .filter(|value| !value.is_empty())
                .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))
        };
        Ok(Self {
            app: required(&info.client)?,
            device_id: required(&info.device_id)?,
            device_name: required(&info.device)?,
            app_version: required(&info.version)?,
        })
    }
}

/// For a user already authenticated: `CanAccessDevice` and
/// `MaxActiveSessions` (403 each), a new token for the device, the session
/// (`remote_ip` is `None` for QuickConnect, which passes no address), and
/// the `AuthenticationResult`.
///
/// # Errors
/// A check fails or a query fails.
pub async fn start_session(
    state: &AppState,
    user: &UserDetails,
    client: &ClientFields,
    remote_ip: Option<IpAddr>,
) -> Result<AuthenticationResult, ApiError> {
    check_session_limits(state, user, &client.device_id)?;
    let token = new_token(state, user.id, client).await?;
    let session = session_activity::log_activity(
        state,
        SessionClient {
            app_name: &client.app,
            app_version: &client.app_version,
            device_id: &client.device_id,
            device_name: &client.device_name,
        },
        remote_ip,
        Some(SessionUser {
            id: user.id,
            name: &user.username,
        }),
        None,
    )
    .await?
    .to_dto();
    let success = AuthenticationEvent {
        user_id: Some(JfGuid::from(user.id)),
        user_name: user.username.clone(),
        device_name: Some(client.device_name.clone()),
        client: Some(client.app.clone()),
        remote_end_point: session.remote_end_point.clone(),
    };
    server_events::publish(state, ServerEvent::AuthenticationSuccess(success));
    // `AuthenticationSucceededLogger`.
    let culture = state.config.server().ui_culture.clone();
    let remote = session.remote_end_point.as_deref();
    let entry = activity_entries::login_succeeded(&culture, user.id, &user.username, remote);
    activity_log::add_activity(state, entry).await;
    Ok(AuthenticationResult {
        access_token: Some(token),
        server_id: Some(state.identity.id.clone()),
        session_info: Some(session),
        user: Some(user_dto(user, &state.config.server(), &state.identity.id)),
    })
}

/// `DeviceManager.CanAccessDevice` and `MaxActiveSessions` (403 each).
fn check_session_limits(
    state: &AppState,
    user: &UserDetails,
    device_id: &str,
) -> Result<(), ApiError> {
    let forbidden = ApiError::Exception(StatusCode::FORBIDDEN);
    if !user_checks::can_access_device(state, user, device_id) {
        return Err(forbidden);
    }
    let limit = user.max_active_sessions;
    if limit >= 1 && state.sessions.count_for_user(user.id) >= usize::try_from(limit).unwrap_or(0) {
        return Err(forbidden);
    }
    Ok(())
}

/// `GetAuthorizationToken`: logs out the user's devices with this device id
/// (ending the user's sessions on that device; Jellyfin ends every user's,
/// so signing in with another user's device id signed them out), then
/// stores a new device with a new token (a GUID in "N" format).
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
        session_events::end_user_device_sessions(state, user_id, &client.device_id);
    }
    let token = Uuid::new_v4().simple().to_string();
    devices
        .create(&foxden_db::NewDevice {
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
