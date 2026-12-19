//! `ActivityLogListener`: Jellyfin's `ActivityLogWebSocketListener`.
//! Administrators and API keys subscribe with `ActivityLogEntryStart`
//! (others are refused, Jellyfin's `AuthenticationException`); every new
//! entry sends `ActivityLogEntry` with an empty list (the empty
//! `MessageId`), a cue to read the log again.

use foxden_auth::AuthorizationInfo;
use foxden_core::PermissionKind;
use foxden_model::JfGuid;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::ActivityLogEntryMessage;

use crate::AppState;
use crate::sessions::periodic_subscribers::Delivery;
use crate::sessions::periodic_subscribers::PeriodicSubscribers;
use crate::sessions::session_sockets::SocketKey;

/// The sockets subscribed to the activity log.
#[derive(Debug, Default)]
pub struct ActivityLogListener {
    subscribers: PeriodicSubscribers<()>,
}

impl ActivityLogListener {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `ActivityLogEntryStart`; false when the caller is no administrator
    /// or `data` is not two numbers.
    pub fn start(&self, socket: SocketKey, auth: &AuthorizationInfo, data: Option<&str>) -> bool {
        let admin = auth.is_api_key
            || auth
                .user
                .as_ref()
                .is_some_and(|user| user.has_permission(PermissionKind::IsAdministrator));
        if !admin {
            tracing::warn!("Only admin users can retrieve the activity log.");
            return false;
        }
        self.subscribers.start(socket, (), data)
    }

    /// `ActivityLogEntryStop`, or the socket closed.
    pub fn stop(&self, socket: &SocketKey) {
        self.subscribers.stop(socket);
    }

    /// An entry was added.
    pub fn notify(&self, state: &AppState, delivery: Delivery) {
        if self.subscribers.is_empty() {
            return;
        }
        let message = ActivityLogEntryMessage {
            data: Some(Vec::new()),
            message_id: JfGuid::default(),
            message_type: SessionMessageType::ActivityLogEntry,
        };
        let Ok(text) = serde_json::to_string(&message) else {
            return;
        };
        self.subscribers
            .send(&state.session_sockets, delivery, |()| Some(text.clone()));
    }
}
