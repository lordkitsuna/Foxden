//! `publish`: a session event reaches the listeners that follow them
//! (Jellyfin's `SessionManager` events; the session list listener so far).

use foxden_core::PermissionKind;
use foxden_model::generated::objects::SessionInfoDto;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::events::activity_entries;
use crate::events::activity_log;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::sessions::session_registry::SessionEvent;
use crate::sessions::session_registry::SharedSession;

/// Tells the listeners about `event`.
pub fn publish(state: &AppState, event: SessionEvent) {
    state
        .feeds
        .sessions
        .notify(&state.sessions, &state.session_sockets, event);
}

/// Ends a device's sessions, every user's (a revoked or deleted device),
/// with `SessionEnded` when one ended, and closes their sockets.
pub fn end_device_sessions(state: &AppState, device_id: &str) {
    announce_ended(state, state.sessions.end_device_sessions(device_id, None));
}

/// Ends `user_id`'s sessions on a device (`Logout`, a new sign-in from
/// it), as [`end_device_sessions`]: another user's session there stays.
pub fn end_user_device_sessions(state: &AppState, user_id: Uuid, device_id: &str) {
    let ended = state.sessions.end_device_sessions(device_id, Some(user_id));
    announce_ended(state, ended);
}

/// Tells the listeners, SyncPlay and the activity log that `ended`'s
/// sessions ended, stops their automatic progress and closes their
/// sockets.
pub fn announce_ended(state: &AppState, ended: Vec<SharedSession>) {
    if ended.is_empty() {
        return;
    }
    publish(state, SessionEvent::Ended);
    for session in &ended {
        state.automatic_progress.stop(session.id());
        state.session_sockets.close_session(session.id());
        let member = foxden_sync_play::SessionId::new(session.id());
        state
            .sync_play
            .change(state, chrono::Utc::now(), |groups, now, out| {
                groups.session_ended(&member, now, out);
            });
        let details = server_events::session_details(session.info());
        server_events::publish(state, ServerEvent::SessionEnd(details));
    }
    let state = state.clone();
    tokio::spawn(async move {
        for session in ended {
            log_session_end(&state, session.info()).await;
        }
    });
}

/// `SessionEndedLogger`.
pub async fn log_session_end(state: &AppState, session: &SessionInfoDto) {
    let culture = state.config.server().ui_culture.clone();
    if let Some(entry) = activity_entries::session_changed(&culture, session, false) {
        activity_log::add_activity(state, entry).await;
    }
}

/// Sends `text` to every session the user is in
/// (`SendMessageToUserSessions`), on each one's latest socket.
pub fn send_to_user(state: &AppState, user_id: Uuid, text: &str) {
    for session_id in state.sessions.session_ids_of_user(user_id) {
        state.session_sockets.send(&session_id, text.to_owned());
    }
}

/// `SendMessageToAdminSessions`: `text` to every session an
/// administrator is in (primary or additional user).
///
/// # Errors
/// A query fails.
pub async fn send_to_admins(state: &AppState, text: &str) -> Result<(), ApiError> {
    let users = state.sessions.user_ids();
    if users.is_empty() {
        return Ok(());
    }
    let mut session_ids: Vec<String> = Vec::new();
    for user in state.database.users().details(&users).await? {
        if user.has_permission(PermissionKind::IsAdministrator) {
            for id in state.sessions.session_ids_of_user(user.id) {
                if !session_ids.contains(&id) {
                    session_ids.push(id);
                }
            }
        }
    }
    for session_id in session_ids {
        state.session_sockets.send(&session_id, text.to_owned());
    }
    Ok(())
}
