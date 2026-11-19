//! `api_router`: the API's routes. P4.1c turns the path list into the
//! route tables checked against the spec.

use axum::Router;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;

use crate::AppState;
use crate::RoutePaths;

/// Every API path template, for case-insensitive matching.
const PATHS: &[&str] = &["/health"];

/// The API routes with their state.
pub fn api_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .with_state(state)
}

/// The API path templates.
#[must_use]
pub fn api_route_paths() -> RoutePaths {
    RoutePaths::new(PATHS.iter().copied())
}

/// ASP.NET's health check endpoint with no checks registered.
async fn health() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/plain")], "Healthy")
}
