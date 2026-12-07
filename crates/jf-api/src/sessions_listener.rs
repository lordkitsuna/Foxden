//! `SessionsListener`: Jellyfin's `SessionInfoWebSocketListener` on
//! `BasePeriodicWebSocketListener`. A socket subscribes with
//! `SessionsStart` (data `"<initial delay ms>,<interval ms>"`) and leaves
//! with `SessionsStop`. Nothing is sent at once: a session event sends
//! the session list (`Sessions`, the empty `MessageId`) to every
//! subscriber, at once for starts, ends, capability changes and playback
//! reports, and for plain activity and automatic progress only to those
//! whose interval has passed since their last list. Administrators and
//! API keys see every session, other users the sessions they are in.

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use jf_auth::AuthorizationInfo;
use jf_core::PermissionKind;
use jf_model::JfGuid;
use jf_model::generated::enums::SessionMessageType;
use jf_model::generated::objects::SessionInfoDto;
use jf_model::generated::objects::SessionsMessage;
use uuid::Uuid;

use crate::session_registry::SessionEvent;
use crate::session_registry::SessionRegistry;
use crate::session_sockets::SessionSockets;
use crate::session_sockets::SocketKey;

/// Whose sessions a subscriber sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Viewer {
    Everyone,
    /// Sessions whose primary or additional user this is.
    User(Uuid),
}

#[derive(Debug)]
struct Subscription {
    socket: SocketKey,
    viewer: Viewer,
    interval: Duration,
    /// `DateLastSendUtc`; none before the first list.
    last_sent: Option<Instant>,
}

/// The sockets subscribed to session lists.
#[derive(Debug, Default)]
pub struct SessionsListener {
    subscriptions: Mutex<Vec<Subscription>>,
}

impl SessionsListener {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Subscription>> {
        self.subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// `SessionsStart`; false when `data` is not two numbers (Jellyfin's
    /// `long.Parse` throws and the message is dropped).
    pub fn start(&self, socket: SocketKey, auth: &AuthorizationInfo, data: Option<&str>) -> bool {
        let Some(interval) = data.and_then(parse_interval) else {
            return false;
        };
        let viewer = match &auth.user {
            Some(user)
                if !auth.is_api_key && !user.has_permission(PermissionKind::IsAdministrator) =>
            {
                Viewer::User(user.id)
            }
            _ => Viewer::Everyone,
        };
        self.lock().push(Subscription {
            socket,
            viewer,
            interval,
            last_sent: None,
        });
        true
    }

    /// `SessionsStop`, or the socket closed.
    pub fn stop(&self, socket: &SocketKey) {
        self.lock()
            .retain(|subscription| subscription.socket != *socket);
    }

    /// A session event: sends the lists that are due.
    pub fn notify(
        &self,
        sessions: &SessionRegistry,
        sockets: &SessionSockets,
        event: SessionEvent,
    ) {
        // `SendData(false)` for activity and automatic progress.
        let force = !matches!(
            event,
            SessionEvent::Activity | SessionEvent::AutomatedProgress
        );
        let mut subscriptions = self.lock();
        if subscriptions.is_empty() {
            return;
        }
        let all = sessions.all();
        let now = Instant::now();
        for subscription in subscriptions.iter_mut() {
            let due = subscription
                .last_sent
                .is_none_or(|sent| now.duration_since(sent) >= subscription.interval);
            if !force && !due {
                continue;
            }
            let Some(text) = sessions_text(&all, subscription.viewer) else {
                continue;
            };
            if sockets.send_to(&subscription.socket, text) {
                subscription.last_sent = Some(now);
            }
        }
    }
}

/// `"<due ms>,<period ms>"`: the period.
fn parse_interval(data: &str) -> Option<Duration> {
    let mut values = data.split(',');
    let _due: i64 = values.next()?.trim().parse().ok()?;
    let period: i64 = values.next()?.trim().parse().ok()?;
    Some(Duration::from_millis(u64::try_from(period).unwrap_or(0)))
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[test]
    fn intervals_parse_as_jellyfin_reads_them() {
        assert_eq!(
            super::parse_interval("0,1500"),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(
            super::parse_interval(" 100 , 2000 "),
            Some(Duration::from_millis(2000))
        );
        assert_eq!(super::parse_interval("1500"), None, "two values");
        assert_eq!(super::parse_interval("a,b"), None);
    }
}
