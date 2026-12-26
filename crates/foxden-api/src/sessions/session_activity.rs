//! Recording a request on its session (`SessionManager.LogSessionActivity`
//! and `RequestHelpers.GetSession`).

use std::net::IpAddr;

use axum::http::StatusCode;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use uuid::Uuid;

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
use crate::sessions::session_registry::SharedSession;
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
/// `guest_owner` names the link creator of a guest's session (which has
/// no user).
///
/// # Errors
/// A required client field is empty, or a query fails.
pub async fn log_activity(
    state: &AppState,
    client: SessionClient<'_>,
    remote_ip: Option<IpAddr>,
    user: Option<SessionUser<'_>>,
    guest_owner: Option<Uuid>,
) -> Result<SharedSession, ApiError> {
    if client.app_name.is_empty() || client.app_version.is_empty() || client.device_id.is_empty() {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    // The device's custom name names a new session only.
    let user_id = user.map(|user| user.id);
    let custom_name = if state
        .sessions
        .has_session(client.app_name, client.device_id, user_id)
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
        guest_owner,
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
        let session = logged.session.info();
        let details = server_events::session_details(session);
        server_events::publish(state, ServerEvent::SessionStart(details));
        let culture = state.config.server().ui_culture.clone();
        if let Some(entry) = activity_entries::session_changed(&culture, session, true) {
            activity_log::add_activity(state, entry).await;
        }
    }
    Ok(logged.session)
}

/// `RequestHelpers.GetSession`: the caller's session from its
/// authorization (client fields from the request or its device), started
/// if needed. An API key's session has no user, nor has a guest's (P21.5:
/// guests are not shown as the link's creator, who is only kept as the
/// session's owner).
///
/// # Errors
/// As [`log_activity`].
pub async fn current_session(
    state: &AppState,
    principal: &AuthorizationInfo,
    remote_ip: IpAddr,
) -> Result<SharedSession, ApiError> {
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
    let guest_owner = principal.user_id.filter(|_| principal.is_guest);
    log_activity(state, client, Some(remote_ip), session_user, guest_owner).await
}
