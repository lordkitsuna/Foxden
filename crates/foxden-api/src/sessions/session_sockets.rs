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

/// One open socket: where its outgoing text goes (none once it was cut
/// off), when it last received data (`LastActivityDate`) and the token it
/// opened with.
#[derive(Debug)]
struct OpenSocket {
    id: u64,
    outgoing: Option<Sender<Outgoing>>,
    last_activity: Instant,
    token: Option<String>,
}

impl OpenSocket {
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
    /// with `token`; none when the session no longer exists.
    pub fn attach(
        &self,
        sessions: &SessionRegistry,
        session_id: &str,
        token: Option<&str>,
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
        sockets
            .by_session
            .entry(session_id.to_owned())
            .or_default()
            .push(OpenSocket {
                id,
                outgoing: Some(outgoing),
                last_activity: Instant::now(),
                token: token.map(str::to_owned),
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

    /// Sends `text` to the session's socket that received data last; false
    /// when it has none open.
    pub fn send(&self, session_id: &str, text: String) -> bool {
        let mut sockets = self.lock();
        let latest = sockets
            .by_session
            .get_mut(session_id)
            .and_then(|open| open.iter_mut().max_by_key(|socket| socket.last_activity));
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

    /// How many sockets of `session_id` are open.
    #[must_use]
    pub fn open_count(&self, session_id: &str) -> usize {
        self.lock().by_session.get(session_id).map_or(0, Vec::len)
    }
}
