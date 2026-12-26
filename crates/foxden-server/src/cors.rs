//! CORS from `ServerConfiguration.CorsHosts`, read per request like
//! Jellyfin's `CorsPolicyProvider`: `*` (or nothing) allows any origin
//! without credentials; a host list allows those origins with credentials.
//! Any method and header are allowed.
//!
//! The web client's pages and files (`/web/`, but the API routes there)
//! get no CORS headers: its pages carry the session's token, and no other
//! site needs to read them (audit, 2026-12-25). Jellyfin serves its web
//! client as static files, which hold no token.

use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::shell_state::ShellState;

/// Which origins the configuration allows.
enum Allowed {
    Any,
    Listed(Vec<String>),
}

/// Answers preflights and adds CORS headers to cross-origin responses.
pub async fn cors(State(state): State<ShellState>, request: Request, next: Next) -> Response {
    let Some(origin) = request.headers().get(header::ORIGIN).cloned() else {
        return next.run(request).await;
    };
    if is_web_client_path(&state, request.uri().path()) {
        return next.run(request).await;
    }
    let hosts = state.app.config.server().cors_hosts.clone();
    let allowed = if hosts.is_empty() || hosts == ["*"] {
        Allowed::Any
    } else {
        Allowed::Listed(hosts)
    };
    let origin_allowed = match &allowed {
        Allowed::Any => true,
        Allowed::Listed(hosts) => origin
            .to_str()
            .is_ok_and(|origin| hosts.iter().any(|host| host.eq_ignore_ascii_case(origin))),
    };
    let preflight = request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    if preflight {
        let mut response = StatusCode::NO_CONTENT.into_response();
        if origin_allowed {
            let headers = response.headers_mut();
            allow_origin(headers, &allowed, origin);
            for (from, to) in [
                (
                    header::ACCESS_CONTROL_REQUEST_METHOD,
                    header::ACCESS_CONTROL_ALLOW_METHODS,
                ),
                (
                    header::ACCESS_CONTROL_REQUEST_HEADERS,
                    header::ACCESS_CONTROL_ALLOW_HEADERS,
                ),
            ] {
                if let Some(value) = request.headers().get(from) {
                    headers.insert(to, value.clone());
                }
            }
        }
        return response;
    }
    let mut response = next.run(request).await;
    if origin_allowed {
        allow_origin(response.headers_mut(), &allowed, origin);
    }
    response
}

/// Whether `path` (the base URL taken off) is the web client's, not an
/// API route below `/web/` (`/web/ConfigurationPages`).
fn is_web_client_path(state: &ShellState, path: &str) -> bool {
    let web = path
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("/web/"));
    web && !state.route_paths.is_api_route(path)
}

fn allow_origin(headers: &mut HeaderMap, allowed: &Allowed, origin: HeaderValue) {
    match allowed {
        Allowed::Any => {
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
        }
        Allowed::Listed(_) => {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                HeaderValue::from_static("true"),
            );
            headers.append(header::VARY, HeaderValue::from_static("Origin"));
        }
    }
}
