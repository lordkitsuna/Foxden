//! `/foxden/Events` (ADR 0061, our extension): the server event feed for
//! plugins, a WebSocket for administrators (an API key or an
//! administrator's token). Query: `Types` (comma-separated event types,
//! all when absent), `Instance` and `After` (resume after that event of
//! that run). The server sends JSON text messages: first `Hello` (this
//! run's `Instance`, the `LastSequence` before the live events, and
//! `Missed` when the resume point is no longer kept or belongs to
//! another run), then the kept events after `After`, then each event as
//! it happens; `Missed` (with the `Count` lost) when the plugin reads
//! too slowly. Anything the plugin sends is ignored; the socket closes
//! when the server stops or a send stalls for 30 seconds. Access is
//! checked when the feed opens: a revoked key keeps its open feed until
//! it reconnects.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::extract::ws::Message;
use axum::extract::ws::WebSocket;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_model::JfGuid;
use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::events::event_hub::EventSubscription;
use crate::events::server_event::EventRecord;
use crate::events::server_event::ServerEvent;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::http::foxden_openapi::QueryDoc;
use crate::http::foxden_openapi::QueryKind;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const EVENT_FEED_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: EVENT_FEED_PATH,
        summary: "A WebSocket of server events (plugins): a Hello notice, then each event as it happens.",
        access: Access::Administrator,
        query: &[
            QueryDoc::optional(
                "Types",
                QueryKind::Text,
                "Only these event types, comma separated.",
            ),
            QueryDoc::optional(
                "After",
                QueryKind::Integer,
                "Replay the events after this sequence number first.",
            ),
            QueryDoc::optional(
                "Instance",
                QueryKind::Text,
                "The instance id the sequence number belongs to.",
            ),
        ],
        body: None,
        answers: &[AnswerDoc::status(101, "The WebSocket.")],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Events/Types",
        summary: "The event types the feed sends.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The types.",
            foxden_openapi::schema::<Vec<String>>,
        )],
    },
];

/// The event feed routes.
pub const EVENT_FEED_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: EVENT_FEED_PATH,
        endpoint: |filter| routing::on(filter, follow),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Events/Types",
        endpoint: |filter| routing::on(filter, event_types),
    },
];

/// The feed's path (Jellyfin's WebSocket middleware leaves it alone).
pub const EVENT_FEED_PATH: &str = "/foxden/Events";

/// How often the feed is pinged.
const PING_INTERVAL: Duration = Duration::from_secs(30);
/// How long a message may take to send before the plugin is dropped.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// A message that is not an event.
#[derive(Debug, Serialize)]
#[serde(tag = "Type", content = "Data")]
enum Notice {
    Hello(Hello),
    Missed(MissedCount),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Hello {
    instance: JfGuid,
    last_sequence: u64,
    missed: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct MissedCount {
    count: u64,
}

/// The event types a plugin follows (all when `None`).
type Wanted = Option<HashSet<&'static str>>;

/// `GET /foxden/Events` (a WebSocket upgrade).
async fn follow(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let wanted = wanted_types(&query)?;
    let after: Option<u64> = query.optional("After")?;
    let instance: Option<Uuid> = query.optional("Instance")?;
    let hub = &state.events;
    let other_run = instance.is_some_and(|instance| instance != hub.instance());
    let mut subscription = hub.subscribe(if other_run { None } else { after });
    subscription.missed |= other_run;
    let hello = Hello {
        instance: JfGuid::from(hub.instance()),
        last_sequence: subscription.last,
        missed: subscription.missed,
    };
    Ok(upgrade.on_upgrade(move |socket| stream(state, socket, hello, subscription, wanted)))
}

/// `GET /foxden/Events/Types`: every event type's name.
async fn event_types(_: Authorized<RequiresElevation>) -> Json<&'static [&'static str]> {
    Json(ServerEvent::TYPES)
}

/// `Types`: known event names only (400 otherwise).
fn wanted_types(query: &QueryParams) -> Result<Wanted, ApiError> {
    let Some(list) = query.get("Types").filter(|list| !list.trim().is_empty()) else {
        return Ok(None);
    };
    let mut wanted = HashSet::new();
    for name in list.split(',') {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let known = ServerEvent::TYPES
            .iter()
            .find(|known| known.eq_ignore_ascii_case(name))
            .ok_or(ApiError::Status(StatusCode::BAD_REQUEST))?;
        wanted.insert(*known);
    }
    Ok(Some(wanted))
}

/// Sends the feed until the plugin or the server goes.
async fn stream(
    state: AppState,
    mut socket: WebSocket,
    hello: Hello,
    subscription: EventSubscription,
    wanted: Wanted,
) {
    let EventSubscription {
        backlog, mut live, ..
    } = subscription;
    if !send(&mut socket, &Notice::Hello(hello)).await {
        return;
    }
    for record in backlog {
        if is_wanted(&wanted, &record) && !send(&mut socket, record.as_ref()).await {
            return;
        }
    }
    let mut ping = tokio::time::interval(PING_INTERVAL);
    // The first tick is immediate.
    ping.tick().await;
    loop {
        tokio::select! {
            received = live.recv() => {
                if !forward(&mut socket, &wanted, received).await {
                    break;
                }
            }
            incoming = socket.recv() => {
                if matches!(incoming, Some(Ok(Message::Close(_)) | Err(_)) | None) {
                    return;
                }
            }
            _ = ping.tick() => {
                let ping = socket.send(Message::Ping(Vec::new().into()));
                if !matches!(tokio::time::timeout(SEND_TIMEOUT, ping).await, Ok(Ok(()))) {
                    return;
                }
            }
            () = state.environment.shutdown.cancelled() => break,
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

/// Sends what the live receiver gave, if the plugin wants it; false
/// once the feed should end.
async fn forward(
    socket: &mut WebSocket,
    wanted: &Wanted,
    received: Result<Arc<EventRecord>, RecvError>,
) -> bool {
    match received {
        Ok(record) => !is_wanted(wanted, &record) || send(socket, record.as_ref()).await,
        Err(RecvError::Lagged(count)) => send(socket, &Notice::Missed(MissedCount { count })).await,
        Err(RecvError::Closed) => false,
    }
}

fn is_wanted(wanted: &Wanted, record: &EventRecord) -> bool {
    wanted
        .as_ref()
        .is_none_or(|wanted| wanted.contains(record.event.type_name()))
}

/// Sends `message` as JSON text; false once the socket is gone or the
/// plugin stopped reading (a send stalls past `SEND_TIMEOUT`).
async fn send<T: Serialize>(socket: &mut WebSocket, message: &T) -> bool {
    let text = match serde_json::to_string(message) {
        Ok(text) => text,
        Err(error) => {
            tracing::error!(%error, "cannot serialize an event");
            return true;
        }
    };
    let sending = socket.send(Message::Text(text.into()));
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, sending).await,
        Ok(Ok(()))
    )
}
