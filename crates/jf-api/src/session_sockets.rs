//! `SessionSockets`: the open WebSockets of each session (Jellyfin's
//! `WebSocketController` sockets). A message to a session goes to its
//! open socket that received data last (`SendMessage`); the session
//! registry learns when a session's first socket opens and its last one
//! closes.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Instant;

use tokio::sync::mpsc::UnboundedSender;

use crate::session_registry::Controller;
use crate::session_registry::SessionRegistry;

/// What a socket is told to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    /// Send a text message.
    Text(String),
    /// Close the socket (the server is stopping, or the socket's token or
    /// session ended).
    Close,
}

/// One open socket: where its outgoing text goes, when it last received
/// data (`LastActivityDate`) and the token it opened with.
#[derive(Debug)]
struct OpenSocket {
    id: u64,
    outgoing: UnboundedSender<Outgoing>,
    last_activity: Instant,
    token: Option<String>,
}

#[derive(Debug, Default)]
struct Sockets {
    by_session: HashMap<String, Vec<OpenSocket>>,
    next_id: u64,
}

/// The open WebSockets, by session id.
#[derive(Debug, Default)]
pub struct SessionSockets {
    sockets: Mutex<Sockets>,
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
        outgoing: UnboundedSender<Outgoing>,
    ) -> Option<SocketKey> {
        if !sessions.set_controller(session_id, Controller::Connected) {
            return None;
        }
        let mut sockets = self.lock();
        sockets.next_id += 1;
        let id = sockets.next_id;
        sockets
            .by_session
            .entry(session_id.to_owned())
            .or_default()
            .push(OpenSocket {
                id,
                outgoing,
                last_activity: Instant::now(),
                token: token.map(str::to_owned),
            });
        Some(SocketKey {
            session_id: session_id.to_owned(),
            id,
        })
    }

    /// The socket closed; the session ends with its last socket (true
    /// then).
    pub fn detach(&self, sessions: &SessionRegistry, key: &SocketKey) -> bool {
        let last = {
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
        };
        last && sessions.set_controller(&key.session_id, Controller::Gone)
    }

    /// Sends `text` to one socket; false when it is closed.
    pub fn send_to(&self, key: &SocketKey, text: String) -> bool {
        let sockets = self.lock();
        let socket = sockets
            .by_session
            .get(&key.session_id)
            .and_then(|open| open.iter().find(|socket| socket.id == key.id));
        socket.is_some_and(|socket| socket.outgoing.send(Outgoing::Text(text)).is_ok())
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
        let sockets = self.lock();
        let latest = sockets
            .by_session
            .get(session_id)
            .and_then(|open| open.iter().max_by_key(|socket| socket.last_activity));
        latest.is_some_and(|socket| socket.outgoing.send(Outgoing::Text(text)).is_ok())
    }

    /// Sends `text` to every open socket of the session (SyncPlay: a
    /// message to the most recent socket alone misses the player when a
    /// second page of the same device was used last); false when it has
    /// none open.
    pub fn send_all(&self, session_id: &str, text: &str) -> bool {
        let sockets = self.lock();
        let mut sent = false;
        for socket in sockets.by_session.get(session_id).into_iter().flatten() {
            sent |= socket
                .outgoing
                .send(Outgoing::Text(text.to_owned()))
                .is_ok();
        }
        sent
    }

    /// Closes every open socket, after what was sent to it before
    /// (Jellyfin closes them all when the server stops).
    pub fn close_all(&self) {
        for open in self.lock().by_session.values() {
            for socket in open {
                let _ = socket.outgoing.send(Outgoing::Close);
            }
        }
    }

    /// Closes the sockets of a session that ended (stricter than
    /// Jellyfin, whose sockets outlive their token: a signed-out,
    /// disabled or deleted user's socket would still get messages).
    pub fn close_session(&self, session_id: &str) {
        for socket in self.lock().by_session.get(session_id).into_iter().flatten() {
            let _ = socket.outgoing.send(Outgoing::Close);
        }
    }

    /// Closes the sockets opened with `token` (a revoked API key).
    pub fn close_token(&self, token: &str) {
        for socket in self.lock().by_session.values().flatten() {
            if socket.token.as_deref() == Some(token) {
                let _ = socket.outgoing.send(Outgoing::Close);
            }
        }
    }

    /// How many sockets of `session_id` are open.
    #[must_use]
    pub fn open_count(&self, session_id: &str) -> usize {
        self.lock().by_session.get(session_id).map_or(0, Vec::len)
    }
}
