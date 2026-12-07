//! `publish`: a session event reaches the listeners that follow them
//! (Jellyfin's `SessionManager` events; the session list listener so far).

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
