//! `publish`: a session event reaches the listeners that follow them
//! (Jellyfin's `SessionManager` events; the session list listener so far).

use jf_core::PermissionKind;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::session_registry::SessionEvent;

/// Tells the listeners about `event`.
pub fn publish(state: &AppState, event: SessionEvent) {
    state
        .sessions_listener
        .notify(&state.sessions, &state.session_sockets, event);
}

/// Ends a device's sessions (`Logout`, a revoked token or device), with
/// `SessionEnded` when one ended.
pub fn end_device_sessions(state: &AppState, device_id: &str) {
    if state.sessions.end_device_sessions(device_id) {
        publish(state, SessionEvent::Ended);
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
