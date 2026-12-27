//! `SessionsListener`: Jellyfin's `SessionInfoWebSocketListener` on
//! `BasePeriodicWebSocketListener`. A socket subscribes with
//! `SessionsStart` (data `"<initial delay ms>,<interval ms>"`) and leaves
//! with `SessionsStop`. Nothing is sent at once: a session event sends
//! the session list (`Sessions`, the empty `MessageId`) to every
//! subscriber, at once for starts, ends, capability changes and playback
//! reports, and for plain activity and automatic progress only to those
//! whose interval has passed since their last list. Administrators and
//! API keys see every session, other users the sessions they are in.
//! Each session carries its `TranscodingInfo`, as `GET /Sessions` gives
//! it (the dashboard replaces its sessions with these lists).

use foxden_auth::AuthorizationInfo;
use foxden_core::PermissionKind;
use foxden_model::JfGuid;
use foxden_model::generated::enums::SessionMessageType;
use serde::Serialize;
use uuid::Uuid;

use crate::AppState;
use crate::sessions::periodic_subscribers::Delivery;
use crate::sessions::periodic_subscribers::PeriodicSubscribers;
use crate::sessions::session_registry;
use crate::sessions::session_registry::SessionEvent;
use crate::sessions::session_registry::SharedSession;
use crate::sessions::session_routes;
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
    pub fn notify(&self, state: &AppState, event: SessionEvent) {
        // `SendData(false)` for activity and automatic progress.
        let delivery = if matches!(
            event,
            SessionEvent::Activity | SessionEvent::AutomatedProgress
        ) {
            Delivery::WhenDue
        } else {
            Delivery::Forced
        };
        // Most automatic progress ticks reach no one.
        if !self.subscribers.reaches_any(delivery) {
            return;
        }
        // The sessions' large parts are shared, not copied; each viewer's
        // list is written once, whatever its number of subscribers.
        let mut all = state.sessions.all_shared();
        for session in &mut all {
            session_routes::fill_transcoding_info(state, session);
        }
        self.subscribers
            .send(&state.session_sockets, delivery, |viewer| {
                sessions_text(&all, viewer)
            });
    }
}

/// `SessionsMessage`, written from shared sessions.
#[derive(Serialize)]
struct SessionsJson<'a> {
    #[serde(rename = "Data")]
    data: Vec<&'a SharedSession>,
    #[serde(rename = "MessageId")]
    message_id: JfGuid,
    #[serde(rename = "MessageType")]
    message_type: SessionMessageType,
}

/// The `Sessions` message for `viewer`.
fn sessions_text(all: &[SharedSession], viewer: Viewer) -> Option<String> {
    let mut shown = Vec::new();
    for session in all {
        let visible = match viewer {
            Viewer::Everyone => true,
            Viewer::User(user) => {
                session_registry::contains_user(session.info(), JfGuid::from(user))
            }
        };
        if visible {
            shown.push(session);
        }
    }
    let message = SessionsJson {
        data: shown,
        message_id: JfGuid::default(),
        message_type: SessionMessageType::Sessions,
    };
    serde_json::to_string(&message).ok()
}
