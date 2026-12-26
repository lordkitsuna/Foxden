//! One client WebSocket (Jellyfin's `WebSocketConnection` with the
//! `SessionWebSocketListener` keep-alive): the caller's session is found
//! or started and bound to the socket; `ForceKeepAlive` (60 seconds) is
//! sent at once and again when the client has been silent for 45 of
//! them; a `KeepAlive` is answered; after 60 silent seconds the socket is
//! no longer watched (it stays open, as Jellyfin leaves it). Messages for
//! the session arrive through `SessionSockets`. When the socket closes,
//! the session ends with its last socket.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use axum::extract::ws::Message;
use axum::extract::ws::WebSocket;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use foxden_model::JfGuid;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::ForceKeepAliveMessage;
use foxden_model::generated::objects::OutboundKeepAliveMessage;
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::sync::mpsc::Receiver;
use uuid::Uuid;

use crate::AppState;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::sessions::session_activity;
use crate::sessions::session_events;
use crate::sessions::session_registry::SessionEvent;
use crate::sessions::session_sockets;
use crate::sessions::session_sockets::Outgoing;
use crate::sessions::session_sockets::SocketKey;
use crate::sessions::session_sockets::SocketOwner;
use crate::sessions::web_socket_message::InboundMessage;
use crate::users::user_checks;

/// `WebSocketLostTimeout`, seconds.
const LOST_TIMEOUT: u64 = 60;
/// The keep-alive check runs every `LOST_TIMEOUT * 0.2` seconds.
const CHECK_INTERVAL: Duration = Duration::from_secs(LOST_TIMEOUT / 5);
/// `ForceKeepAliveFactor`: past `LOST_TIMEOUT * 0.75` seconds of silence
/// the client is reminded.
const REMIND_AFTER: Duration = Duration::from_secs(LOST_TIMEOUT * 3 / 4);
const LOST_AFTER: Duration = Duration::from_secs(LOST_TIMEOUT);

/// Serves `socket` for the caller `auth` from `remote_ip` until it closes.
pub(crate) async fn serve(
    state: AppState,
    auth: Arc<AuthorizationInfo>,
    remote_ip: IpAddr,
    mut socket: WebSocket,
) {
    let session = match session_activity::current_session(&state, &auth, remote_ip).await {
        Ok(session) => session,
        Err(error) => {
            tracing::error!(%remote_ip, ?error, "WS session error");
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    let session_id = session.id().to_owned();
    let (outgoing, queued) = mpsc::channel(session_sockets::QUEUE_LENGTH);
    let owner = SocketOwner {
        token: auth.token.as_deref(),
        user_id: auth.user_id.filter(|id| !id.is_nil()),
    };
    let Some(key) = state
        .session_sockets
        .attach(&state.sessions, &session_id, owner, outgoing)
    else {
        return;
    };
    tracing::info!(%remote_ip, "WS request");
    let mut connection = Connection {
        socket,
        auth,
        key,
        last_keep_alive: Instant::now(),
        watched: true,
    };
    connection.force_keep_alive().await;
    let member = foxden_sync_play::SessionId::new(&session_id);
    state
        .sync_play
        .change(&state, Utc::now(), |groups, now, out| {
            groups.session_connected(&member, now, out);
        });
    connection.run(&state, queued).await;
    state.feeds.sessions.stop(&connection.key);
    state.feeds.scheduled_tasks.stop(&connection.key);
    state.feeds.activity_log.stop(&connection.key);
    tracing::info!(%remote_ip, "WS closed");
    if !state.session_sockets.detach(&connection.key) {
        return;
    }
    let grace = state.session_sockets.grace();
    if !grace.is_zero() {
        tokio::time::sleep(grace).await;
    }
    let ending = state.sessions.get(&connection.key.session_id);
    if state
        .session_sockets
        .end_if_unused(&state.sessions, &connection.key.session_id)
    {
        state.automatic_progress.stop(&connection.key.session_id);
        session_events::publish(&state, SessionEvent::Ended);
        let member = foxden_sync_play::SessionId::new(&connection.key.session_id);
        state
            .sync_play
            .change(&state, Utc::now(), |groups, now, out| {
                groups.session_ended(&member, now, out);
            });
        if let Some(session) = ending {
            let details = server_events::session_details(session.info());
            server_events::publish(&state, ServerEvent::SessionEnd(details));
            session_events::log_session_end(&state, session.info()).await;
        }
    }
}

/// An open socket and its keep-alive watch.
struct Connection {
    socket: WebSocket,
    auth: Arc<AuthorizationInfo>,
    key: SocketKey,
    /// `LastKeepAliveDate`: when it opened or last sent `KeepAlive`.
    last_keep_alive: Instant,
    /// Still on the keep-alive watch list.
    watched: bool,
}

impl Connection {
    /// Until the client closes the socket or it fails.
    async fn run(&mut self, state: &AppState, mut queued: Receiver<Outgoing>) {
        let mut checks = tokio::time::interval(CHECK_INTERVAL);
        checks.reset();
        loop {
            tokio::select! {
                received = self.socket.recv() => {
                    let text = match received {
                        Some(Ok(Message::Text(text))) => text.as_str().to_owned(),
                        Some(Ok(Message::Binary(bytes))) => String::from_utf8_lossy(&bytes).into_owned(),
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    };
                    state.session_sockets.received(&self.key);
                    self.receive(state, &text).await;
                }
                outgoing = queued.recv() => {
                    // None: the socket was cut off for not reading.
                    let Some(Outgoing::Text(text)) = outgoing else {
                        let _ = self.socket.send(Message::Close(None)).await;
                        break;
                    };
                    if self.socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                _ = checks.tick(), if self.watched => self.check_keep_alive().await,
            }
        }
    }

    /// One message from the client: `KeepAlive` is answered, the others
    /// go to the listeners (`ProcessWebSocketMessageReceived`).
    async fn receive(&mut self, state: &AppState, text: &str) {
        let Some(message) = InboundMessage::parse(text) else {
            tracing::debug!(%text, "unreadable WebSocket message");
            return;
        };
        let listens = matches!(
            message.message_type,
            SessionMessageType::SessionsStart
                | SessionMessageType::ScheduledTasksInfoStart
                | SessionMessageType::ActivityLogEntryStart
        );
        if listens && self.auth.is_guest {
            return;
        }
        match message.message_type {
            SessionMessageType::KeepAlive => {
                self.last_keep_alive = Instant::now();
                let reply = OutboundKeepAliveMessage {
                    message_id: new_message_id(),
                    message_type: SessionMessageType::KeepAlive,
                };
                self.send_json(&reply).await;
            }
            SessionMessageType::SessionsStart => {
                let data = message.data.as_deref();
                if !state
                    .feeds
                    .sessions
                    .start(self.key.clone(), &self.auth, data)
                {
                    tracing::warn!(?data, "Failed to process WebSocket message");
                }
            }
            SessionMessageType::SessionsStop => state.feeds.sessions.stop(&self.key),
            SessionMessageType::ScheduledTasksInfoStart if !user_checks::is_admin(&self.auth) => {}
            SessionMessageType::ScheduledTasksInfoStart => {
                let data = message.data.as_deref();
                if !state.feeds.scheduled_tasks.start(self.key.clone(), data) {
                    tracing::warn!(?data, "Failed to process WebSocket message");
                }
            }
            SessionMessageType::ScheduledTasksInfoStop => {
                state.feeds.scheduled_tasks.stop(&self.key);
            }
            SessionMessageType::ActivityLogEntryStart => {
                let data = message.data.as_deref();
                if !state
                    .feeds
                    .activity_log
                    .start(self.key.clone(), &self.auth, data)
                {
                    tracing::warn!(?data, "Failed to process WebSocket message");
                }
            }
            SessionMessageType::ActivityLogEntryStop => {
                state.feeds.activity_log.stop(&self.key);
            }
            _ => {}
        }
    }

    /// `KeepAliveSockets`: remind a quiet client, give up on a lost one.
    async fn check_keep_alive(&mut self) {
        let silent = self.last_keep_alive.elapsed();
        if silent >= LOST_AFTER {
            tracing::info!("Lost 1 WebSockets.");
            self.watched = false;
        } else if silent > REMIND_AFTER {
            self.force_keep_alive().await;
        }
    }

    /// `ForceKeepAliveMessage(60)`.
    async fn force_keep_alive(&mut self) {
        let message = ForceKeepAliveMessage {
            data: i32::try_from(LOST_TIMEOUT).unwrap_or(i32::MAX),
            message_id: new_message_id(),
            message_type: SessionMessageType::ForceKeepAlive,
        };
        self.send_json(&message).await;
    }

    async fn send_json<T: Serialize>(&mut self, message: &T) {
        match serde_json::to_string(message) {
            Ok(text) => {
                let _ = self.socket.send(Message::Text(text.into())).await;
            }
            Err(error) => tracing::error!(%error, "cannot write a WebSocket message"),
        }
    }
}

/// `MessageId`: a new GUID per outbound message.
pub(crate) fn new_message_id() -> JfGuid {
    JfGuid::from(Uuid::new_v4())
}
