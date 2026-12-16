//! `response_time`: Jellyfin's `ResponseTimeMiddleware`. Every answer
//! carries `X-Response-Time-ms` (the milliseconds until its headers), and
//! one slower than `SlowResponseThresholdMs` is logged at debug level
//! while `EnableSlowResponseWarning` is on.

use std::time::Instant;

use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderName;
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;

use crate::AppState;
use crate::ClientOrigin;

/// The header's name.
const RESPONSE_TIME: HeaderName = HeaderName::from_static("x-response-time-ms");

/// The middleware (inside the client origin, which it logs).
pub async fn response_time(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let started = Instant::now();
    let url = request.uri().clone();
    let remote_ip = request
        .extensions()
        .get::<ClientOrigin>()
        .map(|origin| origin.remote_ip);
    let mut response = next.run(request).await;
    let elapsed = started.elapsed();
    let milliseconds = elapsed.as_secs_f64() * 1000.0;
    let server = state.config.server();
    #[expect(
        clippy::cast_precision_loss,
        reason = "thresholds are far below 2^52 milliseconds"
    )]
    let threshold = server.slow_response_threshold_ms as f64;
    if server.enable_slow_response_warning && milliseconds > threshold {
        tracing::debug!(
            %url,
            remote_ip = ?remote_ip,
            ?elapsed,
            status = response.status().as_u16(),
            "Slow HTTP Response"
        );
    }
    if let Ok(value) = HeaderValue::from_str(&milliseconds.to_string()) {
        response.headers_mut().insert(RESPONSE_TIME, value);
    }
    response
}
