//! `app`: the whole HTTP service.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use axum::middleware;
use jf_api::AppState;

use crate::client_origin_layer;
use crate::compression;
use crate::cors;
use crate::request_rewrite;
use crate::shell_state::ShellState;

/// The server: request shaping and CORS around the API and the web client
/// (`/web/`, its WASM package below `web_dir`). Unknown paths are a bare
/// 404 (never a web client page).
pub fn app(state: AppState, web_dir: &Path) -> Router {
    let shell = ShellState {
        route_paths: Arc::new(jf_api::api_route_paths()),
        app: state.clone(),
        proxies: Arc::default(),
    };
    let api = jf_api::api_router(state.clone());
    let routes = Router::new()
        .merge(api.clone())
        .merge(jf_web::web_router(api, web_dir))
        .fallback(|| async { StatusCode::NOT_FOUND });
    // Layers on a router that only has a fallback run before the inner
    // router matches, so the path rewrites decide the route.
    Router::new()
        .fallback_service(routes)
        .layer(compression::layer())
        // Inside the client origin: the pages pass it on to the API.
        .layer(middleware::from_fn(jf_web::keep_api_extensions))
        // Inside the client origin, which it reads; any path (Jellyfin's
        // `WebSocketHandlerMiddleware`).
        .layer(middleware::from_fn_with_state(
            state.clone(),
            jf_api::handle_web_socket,
        ))
        // Inside the client origin, which it reads; before anything else
        // answers (Jellyfin's `IPBasedAccessValidationMiddleware`).
        .layer(middleware::from_fn_with_state(
            state.clone(),
            jf_api::remote_access,
        ))
        // Inside the client origin, which it logs; around everything else
        // (Jellyfin's `ResponseTimeMiddleware`).
        .layer(middleware::from_fn_with_state(state, jf_api::response_time))
        .layer(middleware::from_fn_with_state(
            shell.clone(),
            client_origin_layer::resolve_client_origin,
        ))
        .layer(middleware::from_fn_with_state(shell.clone(), cors::cors))
        .layer(middleware::from_fn_with_state(
            shell,
            request_rewrite::rewrite_request,
        ))
}
