//! `page_guard`: the web client's protection against other sites.
//! - A form sent from anywhere but the client's own origin is refused.
//!   `SameSite=Lax` keeps cross-site posts free of the token. Sibling
//!   subdomains and other ports of the same host count as the same
//!   site, though, so the browser's `Sec-Fetch-Site` must say
//!   `same-origin` (or `none`, typed by the user). A browser too old to
//!   send it must send an `Origin` naming the host it reached (every
//!   browser sends `Origin` on a POST since 2020); a post with neither
//!   is refused, as a sibling subdomain's would otherwise pass (audit,
//!   2026-12-25).
//! - Every answer may be framed only by the client itself (no
//!   clickjacking of its forms), sends the origin alone as referrer, and
//!   is not sniffed.

use axum::extract::Request;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::client_host::ClientHost;

/// The middleware.
pub async fn page_guard(request: Request, next: Next) -> Response {
    let reads_only = [Method::GET, Method::HEAD, Method::OPTIONS].contains(request.method());
    let host = request
        .extensions()
        .get::<ClientHost>()
        .map(|ClientHost(host)| host.as_str());
    let mut response = if reads_only || is_own_origin(request.headers(), host) {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    let headers = response.headers_mut();
    headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static("frame-ancestors 'self'"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Whether the browser says the request came from the client's own
/// origin: `Sec-Fetch-Site`, or without it an `Origin` whose host (and
/// port) is `host`, the one the browser reached.
pub fn is_own_origin(headers: &HeaderMap, host: Option<&str>) -> bool {
    if let Some(site) = headers.get("sec-fetch-site") {
        return site.as_bytes() == b"same-origin" || site.as_bytes() == b"none";
    }
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|origin| origin.to_str().ok());
    let (Some(origin), Some(host)) = (origin, host) else {
        return false;
    };
    let origin = origin.trim().to_ascii_lowercase();
    for (scheme, default_port) in [("http://", ":80"), ("https://", ":443")] {
        if let Some(authority) = origin.strip_prefix(scheme) {
            let host = host.to_ascii_lowercase();
            return without_port(authority, default_port) == without_port(&host, default_port);
        }
    }
    false
}

/// `authority` without `default_port` (`:80`, `:443`) at its end.
fn without_port<'a>(authority: &'a str, default_port: &str) -> &'a str {
    authority.strip_suffix(default_port).unwrap_or(authority)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_own_origin_may_post() {
        let site = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert("sec-fetch-site", HeaderValue::from_static(value));
            headers
        };
        let host = Some("media.example:8096");
        assert!(is_own_origin(&site("same-origin"), host), "the client");
        assert!(is_own_origin(&site("none"), host), "typed by the user");
        assert!(
            !is_own_origin(&site("same-site"), host),
            "a sibling subdomain"
        );
        assert!(!is_own_origin(&site("cross-site"), host), "another site");
    }

    #[test]
    fn without_fetch_metadata_the_origin_must_be_the_host() {
        let origin = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ORIGIN, HeaderValue::from_static(value));
            headers
        };
        let host = Some("media.example:8096");
        assert!(is_own_origin(&origin("http://media.example:8096"), host));
        assert!(is_own_origin(&origin("HTTPS://Media.Example:8096"), host));
        assert!(!is_own_origin(&origin("http://evil.example:8096"), host));
        assert!(
            !is_own_origin(&origin("http://media.example"), host),
            "port"
        );
        assert!(!is_own_origin(&origin("null"), host), "an opaque origin");
        assert!(
            is_own_origin(&origin("https://media.example"), Some("media.example:443")),
            "default ports"
        );
        assert!(
            !is_own_origin(&HeaderMap::new(), host),
            "neither header: refused"
        );
        assert!(
            !is_own_origin(&origin("http://media.example:8096"), None),
            "no host to compare with"
        );
    }
}
