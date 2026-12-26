//! `response_time`: Jellyfin's `ResponseTimeMiddleware`. Every answer
//! carries `X-Response-Time-ms` (the milliseconds until its headers), and
//! one slower than `SlowResponseThresholdMs` is logged at debug level
//! while `EnableSlowResponseWarning` is on.

use std::time::Instant;

use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderName;
use axum::http::HeaderValue;
use axum::http::Uri;
use axum::middleware::Next;
use axum::response::Response;

use crate::AppState;
use crate::ClientOrigin;

/// The header's name.
const RESPONSE_TIME: HeaderName = HeaderName::from_static("x-response-time-ms");

/// Query names whose values are credentials: tokens on stream URLs,
/// `pw` of `/Users/{id}/Authenticate`, sign-in providers' codes.
const SECRET_NAMES: [&str; 8] = [
    "api_key",
    "apikey",
    "accesstoken",
    "token",
    "pw",
    "password",
    "secret",
    "code",
];

/// Paths whose next segment is a credential (as lower-case segments from
/// the root): API keys, SyncPlay guest codes, and the web client's pages
/// for them.
const SECRET_SEGMENTS_AFTER: [&[&str]; 5] = [
    &["auth", "keys"],
    &["foxden", "syncplay", "guestlinks"],
    &["web", "guest"],
    &["web", "syncplay", "links"],
    &["web", "dashboard", "keys"],
];

/// `path` with the credential segments `SECRET_SEGMENTS_AFTER` names
/// replaced.
fn path_without_secrets(path: &str) -> String {
    let mut segments: Vec<&str> = path.split('/').collect();
    for prefix in SECRET_SEGMENTS_AFTER {
        // The first segment is the empty one before the leading `/`.
        let named = segments.get(1..=prefix.len()).is_some_and(|start| {
            start
                .iter()
                .zip(prefix)
                .all(|(segment, name)| segment.eq_ignore_ascii_case(name))
        });
        if named && let Some(secret) = segments.get_mut(prefix.len() + 1) {
            *secret = "***";
        }
    }
    segments.join("/")
}

/// `uri`'s path and query with credentials (path segments, query
/// values) replaced, for the log.
fn without_secrets(uri: &Uri) -> String {
    let path = path_without_secrets(uri.path());
    let Some(query) = uri.query() else {
        return path;
    };
    let mut pairs = Vec::new();
    for pair in query.split('&') {
        let name = pair.split_once('=').map_or(pair, |(name, _)| name);
        if SECRET_NAMES
            .iter()
            .any(|secret| secret.eq_ignore_ascii_case(name))
        {
            pairs.push(format!("{name}=***"));
        } else {
            pairs.push(pair.to_owned());
        }
    }
    format!("{path}?{}", pairs.join("&"))
}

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
        let url = without_secrets(&url);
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

#[cfg(test)]
mod tests {
    use axum::http::Uri;

    #[test]
    fn credentials_stay_out_of_the_log() {
        let uri: Uri = "/Users/x/Authenticate?pw=hunter2&ApiKey=abc&api_key=def&MediaSourceId=m"
            .parse()
            .expect("URI");
        assert_eq!(
            super::without_secrets(&uri),
            "/Users/x/Authenticate?pw=***&ApiKey=***&api_key=***&MediaSourceId=m"
        );
        let plain: Uri = "/System/Info".parse().expect("URI");
        assert_eq!(super::without_secrets(&plain), "/System/Info");
    }

    #[test]
    fn credentials_in_paths_stay_out_of_the_log() {
        for (path, logged) in [
            ("/Auth/Keys/0123abcd", "/Auth/Keys/***"),
            ("/auth/keys/0123abcd", "/auth/keys/***"),
            (
                "/foxden/SyncPlay/GuestLinks/secretcode/Guests",
                "/foxden/SyncPlay/GuestLinks/***/Guests",
            ),
            ("/web/guest/secretcode", "/web/guest/***"),
            (
                "/web/syncplay/links/secretcode/revoke",
                "/web/syncplay/links/***/revoke",
            ),
            (
                "/web/dashboard/keys/0123abcd/revoke",
                "/web/dashboard/keys/***/revoke",
            ),
            ("/Auth/Keys", "/Auth/Keys"),
            ("/foxden/SyncPlay/GuestLinks", "/foxden/SyncPlay/GuestLinks"),
            ("/Items/abc/Images", "/Items/abc/Images"),
        ] {
            let uri: Uri = path.parse().expect("URI");
            assert_eq!(super::without_secrets(&uri), logged, "{path}");
        }
        let both: Uri = "/Auth/Keys/abc?api_key=def".parse().expect("URI");
        assert_eq!(super::without_secrets(&both), "/Auth/Keys/***?api_key=***");
    }
}
