//! Request shaping before routing, in Jellyfin's middleware order:
//! `BaseUrlRedirectionMiddleware`, `app.Map(BaseUrl)`, the legacy `/emby`
//! and `/mediabrowser` prefixes (`LegacyEmbyRouteRewriteMiddleware`), the
//! `/web` directory redirect, `RobotsRedirectionMiddleware`, and
//! case-insensitive route matching. The base URL goes on to the web
//! client as a request extension (`foxden_web::BasePath`).

use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::Uri;
use axum::http::header;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Response;
use foxden_web::BasePath;

use crate::relative_uri;
use crate::shell_state::ShellState;

/// Where `/` (or anything outside the base URL) is sent
/// (`DefaultRedirectPath`).
const DEFAULT_REDIRECT: &str = "web/";

/// Redirects or rewrites the request path, then routes it.
pub async fn rewrite_request(
    State(state): State<ShellState>,
    request: Request,
    next: Next,
) -> Response {
    let base_url = state.app.config.network().base_url.clone();
    let path = request.uri().path().to_owned();
    if let Some(redirect) = base_url_redirect(&path, &base_url) {
        return redirect;
    }
    let mut local = strip_base_url(&path, &base_url).unwrap_or(&path).to_owned();
    for legacy in ["/emby", "/mediabrowser"] {
        if let Some(rest) = strip_prefix_ignore_case(&local, legacy)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            local = rest.to_owned();
            break;
        }
    }
    if local.is_empty() {
        local.push('/');
    }
    if local.eq_ignore_ascii_case("/web") {
        let query = request
            .uri()
            .query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default();
        return redirect(
            StatusCode::MOVED_PERMANENTLY,
            &format!("{base_url}/web/{query}"),
        );
    }
    if local.eq_ignore_ascii_case("/robots.txt") {
        return redirect(StatusCode::FOUND, "web/robots.txt");
    }
    // Only API templates match, so web client files keep their own case;
    // `/web/ConfigurationPages` is an API route in any case.
    if let Some(canonical) = state.route_paths.canonicalize(&local) {
        local = canonical;
    }
    let mut request = with_path(request, &local);
    request.extensions_mut().insert(BasePath(base_url));
    next.run(request).await
}

/// `BaseUrlRedirectionMiddleware`: the empty path, the base URL itself
/// (with or without `/`), and paths outside it go to the web client;
/// `/health` goes to the base URL's health check.
fn base_url_redirect(path: &str, base_url: &str) -> Option<Response> {
    let outside = path.is_empty()
        || path.eq_ignore_ascii_case(base_url)
        || path.eq_ignore_ascii_case(&format!("{base_url}/"))
        || strip_base_url(path, base_url).is_none();
    if !outside {
        return None;
    }
    if path.eq_ignore_ascii_case("/health") || path.eq_ignore_ascii_case("/health/") {
        return Some(redirect(StatusCode::FOUND, &format!("{base_url}/health")));
    }
    let target = format!("{base_url}/{DEFAULT_REDIRECT}");
    Some(redirect(
        StatusCode::FOUND,
        &relative_uri::relative_path(path, &target),
    ))
}

fn redirect(status: StatusCode, location: &str) -> Response {
    let mut response = status.into_response();
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

/// `path` below the base URL: the base URL a whole segment (`/jf/x`,
/// not `/jfx`), as ASP.NET's `UsePathBase` matches it.
fn strip_base_url<'path>(path: &'path str, base_url: &str) -> Option<&'path str> {
    strip_prefix_ignore_case(path, base_url).filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `text` without `prefix`, ignoring ASCII case (`prefix` may be empty).
fn strip_prefix_ignore_case<'text>(text: &'text str, prefix: &str) -> Option<&'text str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// The request with its path replaced (query kept).
fn with_path(mut request: Request, path: &str) -> Request {
    if request.uri().path() == path {
        return request;
    }
    let path_and_query = match request.uri().query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_owned(),
    };
    let mut parts = request.uri().clone().into_parts();
    if let Ok(path_and_query) = path_and_query.parse() {
        parts.path_and_query = Some(path_and_query);
        if let Ok(uri) = Uri::from_parts(parts) {
            *request.uri_mut() = uri;
        }
    }
    request
}
