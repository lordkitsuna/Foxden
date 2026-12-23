//! Recording a request on its session (`SessionManager.LogSessionActivity`
//! and `RequestHelpers.GetSession`).

use std::net::IpAddr;

use axum::http::StatusCode;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use foxden_model::generated::objects::SessionInfoDto;

use crate::ApiError;
use crate::AppState;
use crate::SessionActivity;
use crate::SessionEvent;
use crate::SessionUser;
use crate::events::activity_entries;
use crate::events::activity_log;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::sessions::session_events;
use crate::users::user_checks;

/// The client a session belongs to.
#[derive(Debug, Clone, Copy)]
pub struct SessionClient<'a> {
    pub app_name: &'a str,
    pub app_version: &'a str,
    pub device_id: &'a str,
    pub device_name: &'a str,
}

/// `LogSessionActivity`: client name, version and device id must be
/// non-empty (`ArgumentException`, 400); a new session takes the device's
/// custom name; the user's last activity moves when older than 60 seconds.
///
/// # Errors
/// A required client field is empty, or a query fails.
pub async fn log_activity(
    state: &AppState,
    client: SessionClient<'_>,
    remote_ip: Option<IpAddr>,
    user: Option<SessionUser<'_>>,
) -> Result<SessionInfoDto, ApiError> {
    if client.app_name.is_empty() || client.app_version.is_empty() || client.device_id.is_empty() {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    // The device's custom name names a new session only.
    let custom_name = if state
        .sessions
        .has_session(client.app_name, client.device_id)
    {
        None
    } else {
        state
            .database
            .devices()
            .custom_name(client.device_id)
            .await?
    };
    let now = Utc::now();
    let logged = state.sessions.log_activity(&SessionActivity {
        app_name: client.app_name,
        app_version: client.app_version,
        device_id: client.device_id,
        device_name: client.device_name,
        custom_device_name: custom_name.as_deref(),
        remote_end_point: remote_ip.map(|ip| ip.to_canonical().to_string()).as_deref(),
        user,
        server_id: &state.identity.id,
        now,
    });
    if let Some(user) = user
        && logged.write_user_activity
    {
        state.database.users().touch_activity(user.id, now).await?;
    }
    if let Some(ended) = logged.ended {
        session_events::announce_ended(state, vec![ended]);
    }
    if let Some(event) = logged.event {
        session_events::publish(state, event);
    }
    if logged.event == Some(SessionEvent::Started) {
        let details = server_events::session_details(&logged.session);
        server_events::publish(state, ServerEvent::SessionStart(details));
        let culture = state.config.server().ui_culture.clone();
        if let Some(entry) = activity_entries::session_changed(&culture, &logged.session, true) {
            activity_log::add_activity(state, entry).await;
        }
    }
    Ok(logged.session)
}

/// `RequestHelpers.GetSession`: the caller's session from its
/// authorization (client fields from the request or its device), started
/// if needed. An API key's session has no user, nor has a guest's (P21.5:
/// guests are not shown as the link's creator).
///
/// # Errors
/// As [`log_activity`].
pub async fn current_session(
    state: &AppState,
    principal: &AuthorizationInfo,
    remote_ip: IpAddr,
) -> Result<SessionInfoDto, ApiError> {
    // The name as authentication read it, without another query.
    let user_name = match (principal.user_id, &principal.user) {
        (Some(id), Some(user)) if !id.is_nil() && !principal.is_guest => {
            Some((id, user.username.clone()))
        }
        (Some(id), None) if !id.is_nil() && !principal.is_guest => {
            user_checks::find_user(state, id)
                .await?
                .map(|user| (user.id, user.username))
        }
        _ => None,
    };
    let client = SessionClient {
        app_name: principal.client.as_deref().unwrap_or_default(),
        app_version: principal.version.as_deref().unwrap_or_default(),
        device_id: principal.device_id.as_deref().unwrap_or_default(),
        device_name: principal.device.as_deref().unwrap_or_default(),
    };
    let session_user = user_name.as_ref().map(|(id, name)| SessionUser {
        id: *id,
        name: name.as_str(),
    });
    log_activity(state, client, Some(remote_ip), session_user).await
}
