//! `SessionSockets`: the open WebSockets of each session (Jellyfin's
//! `WebSocketController` sockets). A message to a session goes to its
//! open socket that received data last (`SendMessage`); the session
//! registry learns when a session's first socket opens and when it has
//! had none for `grace` (Jellyfin ends it with its last socket: a page
//! reload would then log the user offline and online again).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::error::TrySendError;
use uuid::Uuid;

use crate::sessions::session_registry::Controller;
use crate::sessions::session_registry::SessionRegistry;

/// What a socket is told to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    /// Send a text message.
    Text(String),
    /// Close the socket (the server is stopping, or the socket's token or
    /// session ended).
    Close,
}

/// How many messages may wait for one socket: a client that stops
/// reading is cut off instead of growing the queue without end.
pub const QUEUE_LENGTH: usize = 512;

/// How many sockets one session may have open: another one closes the
/// least recently active (a client opening sockets without end would
/// otherwise hold them all).
pub const MAX_SOCKETS_PER_SESSION: usize = 4;

/// Who opened a socket: its token and the user it acts for (a guest's
/// link creator), whose policy changes close it.
#[derive(Debug, Clone, Copy, Default)]
pub struct SocketOwner<'a> {
    pub token: Option<&'a str>,
    pub user_id: Option<Uuid>,
}

/// One open socket: where its outgoing text goes (none once it was cut
/// off), when it last received data (`LastActivityDate`), and the token
/// and user it opened with.
#[derive(Debug)]
struct OpenSocket {
    id: u64,
    outgoing: Option<Sender<Outgoing>>,
    last_activity: Instant,
    token: Option<String>,
    user_id: Option<Uuid>,
}

impl OpenSocket {
    /// Whether messages still reach it: not cut off, and its connection
    /// still reads its queue.
    fn is_open(&self) -> bool {
        self.outgoing
            .as_ref()
            .is_some_and(|outgoing| !outgoing.is_closed())
    }

    /// Queues `message`; false when the socket is closed or was cut off.
    /// A full queue cuts the socket off: dropping its sender ends the
    /// connection once it has sent what was queued.
    fn push(&mut self, message: Outgoing) -> bool {
        let Some(outgoing) = &self.outgoing else {
            return false;
        };
        match outgoing.try_send(message) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("a WebSocket client is not reading its messages; closing it");
                self.outgoing = None;
                false
            }
            Err(TrySendError::Closed(_)) => false,
        }
    }
}

#[derive(Debug, Default)]
struct Sockets {
    by_session: HashMap<String, Vec<OpenSocket>>,
    next_id: u64,
}

/// How long a session outlives its last socket: long enough for a
/// browser to reload a page and reconnect.
const GRACE: Duration = Duration::from_secs(10);

/// The open WebSockets, by session id.
#[derive(Debug)]
pub struct SessionSockets {
    sockets: Mutex<Sockets>,
    grace: Duration,
}

impl Default for SessionSockets {
    fn default() -> Self {
        Self::with_grace(GRACE)
    }
}

/// A socket as `SessionSockets` knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocketKey {
    pub session_id: String,
    pub id: u64,
}

impl SessionSockets {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sessions end `grace` after their last socket closed (tests: none).
    #[must_use]
    pub fn with_grace(grace: Duration) -> Self {
        Self {
            sockets: Mutex::default(),
            grace,
        }
    }

    /// How long a session outlives its last socket.
    #[must_use]
    pub fn grace(&self) -> Duration {
        self.grace
    }

    fn lock(&self) -> MutexGuard<'_, Sockets> {
        self.sockets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `EnsureController` + `AddWebSocket`: a socket of `session_id` opened
    /// by `owner`; none when the session no longer exists. A session with
    /// [`MAX_SOCKETS_PER_SESSION`] open closes its least recently active
    /// one first.
    pub fn attach(
        &self,
        sessions: &SessionRegistry,
        session_id: &str,
        owner: SocketOwner<'_>,
        outgoing: Sender<Outgoing>,
    ) -> Option<SocketKey> {
        // Locked before the registry, as in `end_if_unused`: a session
        // cannot end between the two.
        let mut sockets = self.lock();
        if !sessions.set_controller(session_id, Controller::Connected) {
            return None;
        }
        sockets.next_id += 1;
        let id = sockets.next_id;
        let open = sockets.by_session.entry(session_id.to_owned()).or_default();
        if open.len() >= MAX_SOCKETS_PER_SESSION {
            let oldest = open
                .iter()
                .enumerate()
                .min_by_key(|(_, socket)| socket.last_activity)
                .map(|(index, _)| index);
            if let Some(index) = oldest {
                let mut closed = open.remove(index);
                closed.push(Outgoing::Close);
            }
        }
        open.push(OpenSocket {
            id,
            outgoing: Some(outgoing),
            last_activity: Instant::now(),
            token: owner.token.map(str::to_owned),
            user_id: owner.user_id,
        });
        Some(SocketKey {
            session_id: session_id.to_owned(),
            id,
        })
    }

    /// The socket closed; true when it was its session's last one (call
    /// `end_if_unused` once the grace is over).
    pub fn detach(&self, key: &SocketKey) -> bool {
        let mut sockets = self.lock();
        let Some(open) = sockets.by_session.get_mut(&key.session_id) else {
            return false;
        };
        open.retain(|socket| socket.id != key.id);
        let last = open.is_empty();
        if last {
            sockets.by_session.remove(&key.session_id);
        }
        last
    }

    /// Ends `session_id` (`CloseIfNeededAsync`) unless a socket opened
    /// for it again; true when it ended.
    pub fn end_if_unused(&self, sessions: &SessionRegistry, session_id: &str) -> bool {
        let sockets = self.lock();
        !sockets.by_session.contains_key(session_id)
            && sessions.set_controller(session_id, Controller::Gone)
    }

    /// Sends `text` to one socket; false when it is closed.
    pub fn send_to(&self, key: &SocketKey, text: String) -> bool {
        let mut sockets = self.lock();
        let socket = sockets
            .by_session
            .get_mut(&key.session_id)
            .and_then(|open| open.iter_mut().find(|socket| socket.id == key.id));
        socket.is_some_and(|socket| socket.push(Outgoing::Text(text)))
    }

    /// The socket received data (`LastActivityDate`).
    pub fn received(&self, key: &SocketKey) {
        let mut sockets = self.lock();
        let open = sockets.by_session.get_mut(&key.session_id);
        if let Some(socket) =
            open.and_then(|open| open.iter_mut().find(|socket| socket.id == key.id))
        {
            socket.last_activity = Instant::now();
        }
    }

    /// Sends `text` to the session's open socket that received data last
    /// (Jellyfin picks among the sockets in the `Open` state: one cut off
    /// or whose connection ended is passed over); false when it has none
    /// open.
    pub fn send(&self, session_id: &str, text: String) -> bool {
        let mut sockets = self.lock();
        let latest = sockets.by_session.get_mut(session_id).and_then(|open| {
            open.iter_mut()
                .filter(|socket| socket.is_open())
                .max_by_key(|socket| socket.last_activity)
        });
        latest.is_some_and(|socket| socket.push(Outgoing::Text(text)))
    }

    /// Sends `text` to every open socket of the session (SyncPlay: a
    /// message to the most recent socket alone misses the player when a
    /// second page of the same device was used last); false when it has
    /// none open.
    pub fn send_all(&self, session_id: &str, text: &str) -> bool {
        let mut sockets = self.lock();
        let mut sent = false;
        for socket in sockets.by_session.get_mut(session_id).into_iter().flatten() {
            sent |= socket.push(Outgoing::Text(text.to_owned()));
        }
        sent
    }

    /// Closes every open socket, after what was sent to it before
    /// (Jellyfin closes them all when the server stops).
    pub fn close_all(&self) {
        for socket in self.lock().by_session.values_mut().flatten() {
            socket.push(Outgoing::Close);
        }
    }

    /// Closes the sockets of a session that ended (stricter than
    /// Jellyfin, whose sockets outlive their token: a signed-out,
    /// disabled or deleted user's socket would still get messages).
    pub fn close_session(&self, session_id: &str) {
        for socket in self
            .lock()
            .by_session
            .get_mut(session_id)
            .into_iter()
            .flatten()
        {
            socket.push(Outgoing::Close);
        }
    }

    /// Closes the sockets opened with `token` (a revoked API key).
    pub fn close_token(&self, token: &str) {
        for socket in self.lock().by_session.values_mut().flatten() {
            if socket.token.as_deref() == Some(token) {
                socket.push(Outgoing::Close);
            }
        }
    }

    /// Closes the sockets opened for `user_id` (its own and its guests'):
    /// a socket keeps the rights it had when it opened, so a change to
    /// them makes the client open a new one.
    pub fn close_user(&self, user_id: Uuid) {
        for socket in self.lock().by_session.values_mut().flatten() {
            if socket.user_id == Some(user_id) {
                socket.push(Outgoing::Close);
            }
        }
    }

    /// How many sockets of `session_id` are open.
    #[must_use]
    pub fn open_count(&self, session_id: &str) -> usize {
        self.lock().by_session.get(session_id).map_or(0, Vec::len)
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use tokio::sync::mpsc;
    use tokio::sync::mpsc::Receiver;

    use super::*;
    use crate::sessions::session_registry::SessionActivity;

    /// A session without a user, by its id.
    fn session(sessions: &SessionRegistry) -> String {
        let activity = SessionActivity {
            app_name: "Web",
            app_version: "1",
            device_id: "dev",
            device_name: "Phone",
            custom_device_name: None,
            remote_end_point: None,
            user: None,
            guest_owner: None,
            server_id: "s",
            now: Utc::now(),
        };
        sessions.log_activity(&activity).session.id().to_owned()
    }

    fn open(
        sockets: &SessionSockets,
        sessions: &SessionRegistry,
        session_id: &str,
        owner: SocketOwner<'_>,
    ) -> (SocketKey, Receiver<Outgoing>) {
        let (outgoing, queued) = mpsc::channel(QUEUE_LENGTH);
        let key = sockets
            .attach(sessions, session_id, owner, outgoing)
            .expect("the session exists");
        (key, queued)
    }

    #[test]
    fn a_session_has_a_bounded_number_of_sockets() {
        let sessions = SessionRegistry::new();
        let sockets = SessionSockets::new();
        let id = session(&sessions);
        let mut opened = Vec::new();
        for _ in 0..MAX_SOCKETS_PER_SESSION {
            opened.push(open(&sockets, &sessions, &id, SocketOwner::default()));
        }
        assert_eq!(sockets.open_count(&id), MAX_SOCKETS_PER_SESSION);
        let (_newest, _queued) = open(&sockets, &sessions, &id, SocketOwner::default());
        assert_eq!(
            sockets.open_count(&id),
            MAX_SOCKETS_PER_SESSION,
            "one more closes one"
        );
        let (first, first_queued) = &mut opened[0];
        assert_eq!(
            first_queued.try_recv().ok(),
            Some(Outgoing::Close),
            "the least recently active"
        );
        assert!(!sockets.send_to(first, "gone".to_owned()));
        let (second, second_queued) = &mut opened[1];
        assert!(second_queued.try_recv().is_err(), "the others stay open");
        assert!(sockets.send_to(second, "still here".to_owned()));
    }

    #[test]
    fn a_message_passes_over_a_socket_no_longer_open() {
        let sessions = SessionRegistry::new();
        let sockets = SessionSockets::new();
        let id = session(&sessions);
        let (_older, mut older_queued) = open(&sockets, &sessions, &id, SocketOwner::default());
        let (newer, newer_queued) = open(&sockets, &sessions, &id, SocketOwner::default());
        sockets.received(&newer);
        // Its connection ended but has not detached yet.
        drop(newer_queued);
        assert!(
            sockets.send(&id, "hello".to_owned()),
            "the open one takes it"
        );
        assert_eq!(
            older_queued.try_recv().ok(),
            Some(Outgoing::Text("hello".to_owned()))
        );
    }

    #[test]
    fn a_users_sockets_close() {
        let sessions = SessionRegistry::new();
        let sockets = SessionSockets::new();
        let id = session(&sessions);
        let user = Uuid::new_v4();
        let owner = SocketOwner {
            token: Some("token"),
            user_id: Some(user),
        };
        let (_users, mut users_queued) = open(&sockets, &sessions, &id, owner);
        let (_others, mut others_queued) = open(&sockets, &sessions, &id, SocketOwner::default());
        sockets.close_user(user);
        assert_eq!(users_queued.try_recv().ok(), Some(Outgoing::Close));
        assert!(others_queued.try_recv().is_err(), "another's stays open");
    }
}
