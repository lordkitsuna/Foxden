//! `page_guard`: the web client's protection against other sites.
//! - A form sent from anywhere but the client's own origin is refused.
//!   `SameSite=Lax` keeps cross-site posts free of the token. Sibling
//!   subdomains and other ports of the same host count as the same
//!   site, though, so the browser's `Sec-Fetch-Site` must say
//!   `same-origin` (or `none`, typed by the user). A browser too old to
//!   send it is let through, as the cookie still guards against
//!   cross-site posts.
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

/// The middleware.
pub async fn page_guard(request: Request, next: Next) -> Response {
    let reads_only = [Method::GET, Method::HEAD, Method::OPTIONS].contains(request.method());
    let mut response = if reads_only || is_own_origin(request.headers()) {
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
/// origin (or says nothing).
pub fn is_own_origin(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .is_none_or(|site| site.as_bytes() == b"same-origin" || site.as_bytes() == b"none")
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
        assert!(is_own_origin(&HeaderMap::new()), "old browsers");
        assert!(is_own_origin(&site("same-origin")), "the client");
        assert!(is_own_origin(&site("none")), "typed by the user");
        assert!(!is_own_origin(&site("same-site")), "a sibling subdomain");
        assert!(!is_own_origin(&site("cross-site")), "another site");
    }
}
