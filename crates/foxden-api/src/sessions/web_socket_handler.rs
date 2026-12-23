//! `handle_web_socket`: Jellyfin's `WebSocketHandlerMiddleware`. A
//! WebSocket upgrade request on any path (clients use `/socket`) is taken
//! over: without a valid token it is refused (`SecurityException`, 403);
//! otherwise the socket is accepted and served by
//! `web_socket_connection`. Every other request goes on, and so does an
//! upgrade to our event feed (`/foxden/Events`), which its route serves.

use axum::extract::FromRequestParts;
use axum::extract::Request;
use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::ApiError;
use crate::AppState;
use crate::ClientOrigin;
use crate::RequestAuth;
use crate::events::event_feed_routes;
use crate::sessions::web_socket_connection;

/// The largest message a client may send (tungstenite's default: 64 MiB,
/// buffered whole before it is read). Clients send keep-alives and short
/// SyncPlay or session messages.
const MAX_MESSAGE_SIZE: usize = 1024 * 1024;

/// The middleware (layer it inside the client origin resolution).
pub async fn handle_web_socket(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let feed = request
        .uri()
        .path()
        .eq_ignore_ascii_case(event_feed_routes::EVENT_FEED_PATH);
    if feed || !is_web_socket_request(request.method(), request.headers()) {
        return next.run(request).await;
    }
    let (mut parts, _body) = request.into_parts();
    let auth = match RequestAuth::of(&mut parts, &state).await {
        Ok(auth) if auth.succeeded => auth,
        Ok(_) => return ApiError::Exception(StatusCode::FORBIDDEN).into_response(),
        Err(error) => return error.into_response(),
    };
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade
            .max_message_size(MAX_MESSAGE_SIZE)
            .max_frame_size(MAX_MESSAGE_SIZE),
        Err(rejection) => return rejection.into_response(),
    };
    let origin = parts
        .extensions
        .get::<ClientOrigin>()
        .cloned()
        .unwrap_or_else(ClientOrigin::unknown);
    let info = auth.info;
    upgrade.on_upgrade(move |socket| {
        web_socket_connection::serve(state, info, origin.remote_ip, socket)
    })
}

/// `HttpContext.WebSockets.IsWebSocketRequest`: a GET asking to upgrade
/// to `websocket`.
fn is_web_socket_request(method: &Method, headers: &HeaderMap) -> bool {
    let has_token = |name: header::HeaderName, token: &str| {
        headers.get_all(name).iter().any(|value| {
            value.to_str().is_ok_and(|value| {
                value
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case(token))
            })
        })
    };
    method == Method::GET
        && has_token(header::CONNECTION, "upgrade")
        && has_token(header::UPGRADE, "websocket")
}
