//! `SessionsListener`: Jellyfin's `SessionInfoWebSocketListener` on
//! `BasePeriodicWebSocketListener`. A socket subscribes with
//! `SessionsStart` (data `"<initial delay ms>,<interval ms>"`) and leaves
//! with `SessionsStop`. Nothing is sent at once: a session event sends
//! the session list (`Sessions`, the empty `MessageId`) to every
//! subscriber, at once for starts, ends, capability changes and playback
//! reports, and for plain activity and automatic progress only to those
//! whose interval has passed since their last list. Administrators and
//! API keys see every session, other users the sessions they are in.

use foxden_auth::AuthorizationInfo;
use foxden_core::PermissionKind;
use foxden_model::JfGuid;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::SessionInfoDto;
use foxden_model::generated::objects::SessionsMessage;
use uuid::Uuid;

use crate::sessions::periodic_subscribers::Delivery;
use crate::sessions::periodic_subscribers::PeriodicSubscribers;
use crate::sessions::session_registry::SessionEvent;
use crate::sessions::session_registry::SessionRegistry;
use crate::sessions::session_sockets::SessionSockets;
use crate::sessions::session_sockets::SocketKey;

/// Whose sessions a subscriber sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Viewer {
    Everyone,
    /// Sessions whose primary or additional user this is.
    User(Uuid),
}

/// The sockets subscribed to session lists.
#[derive(Debug, Default)]
pub struct SessionsListener {
    subscribers: PeriodicSubscribers<Viewer>,
}

impl SessionsListener {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `SessionsStart`; false when `data` is not two numbers.
    pub fn start(&self, socket: SocketKey, auth: &AuthorizationInfo, data: Option<&str>) -> bool {
        let viewer = match &auth.user {
            Some(user)
                if !auth.is_api_key && !user.has_permission(PermissionKind::IsAdministrator) =>
            {
                Viewer::User(user.id)
            }
            _ => Viewer::Everyone,
        };
        self.subscribers.start(socket, viewer, data)
    }

    /// `SessionsStop`, or the socket closed.
    pub fn stop(&self, socket: &SocketKey) {
        self.subscribers.stop(socket);
    }

    /// A session event: sends the lists that are due.
    pub fn notify(
        &self,
        sessions: &SessionRegistry,
        sockets: &SessionSockets,
        event: SessionEvent,
    ) {
        // `SendData(false)` for activity and automatic progress.
        let delivery = if matches!(
            event,
            SessionEvent::Activity | SessionEvent::AutomatedProgress
        ) {
            Delivery::WhenDue
        } else {
            Delivery::Forced
        };
        // Copying every session (each playing one with its queue's items)
        // on every automatic progress tick costs; most ticks reach no one.
        if !self.subscribers.reaches_any(delivery) {
            return;
        }
        let all = sessions.all();
        self.subscribers
            .send(sockets, delivery, |viewer| sessions_text(&all, viewer));
    }
}

/// The `Sessions` message for `viewer`.
fn sessions_text(all: &[SessionInfoDto], viewer: Viewer) -> Option<String> {
    let mut shown = Vec::new();
    for session in all {
        let visible = match viewer {
            Viewer::Everyone => true,
            Viewer::User(user) => {
                let user = JfGuid::from(user);
                session.user_id == user
                    || session
                        .additional_users
                        .iter()
                        .flatten()
                        .any(|additional| additional.user_id == user)
            }
        };
        if visible {
            shown.push(session.clone());
        }
    }
    let message = SessionsMessage {
        data: Some(shown),
        message_id: JfGuid::default(),
        message_type: SessionMessageType::Sessions,
    };
    serde_json::to_string(&message).ok()
}
