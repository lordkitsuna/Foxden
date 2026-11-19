//! The web client under `/web/`: static files, `index.html` for unknown
//! paths inside `/web/` only (client-side routes), HTML not cached.

use std::path::Path;

use axum::Router;
use axum::extract::Request;
use axum::http::HeaderValue;
use axum::http::header;
use axum::middleware;
use axum::middleware::Next;
use axum::response::Response;
use tower_http::services::ServeDir;
use tower_http::services::ServeFile;

/// The `/web` router.
pub fn web_client(web_dir: &Path) -> Router {
    let files = ServeDir::new(web_dir).fallback(ServeFile::new(web_dir.join("index.html")));
    Router::new()
        .nest_service("/web", files)
        .layer(middleware::from_fn(no_cache_html))
}

/// Jellyfin sends `index.html` with `Cache-Control: no-cache`.
async fn no_cache_html(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let is_html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    if is_html {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    response
}
