//! Server wiring (L5): static web assets behind an axum router.

use std::path::Path;

use axum::Router;
use tower_http::services::{ServeDir, ServeFile};

/// Build the HTTP router: serve static files from `web_dir`, with every
/// unknown path (SPA client routes) falling back to `web_dir/index.html`.
pub fn app(web_dir: &Path) -> Router {
    Router::new().fallback_service(
        // `append_index_html_on_directories` is on by default, so `GET /`
        // serves `index.html`; unknown paths (SPA client routes) fall back
        // to the same file, keeping their 200 status.
        ServeDir::new(web_dir).fallback(ServeFile::new(web_dir.join("index.html"))),
    )
}
