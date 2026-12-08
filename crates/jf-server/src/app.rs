//! `app`: the whole HTTP service.

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use axum::middleware;
use jf_api::AppState;

use crate::client_origin_layer;
use crate::cors;
use crate::request_rewrite;
use crate::shell_state::ShellState;
use crate::web_client;
use crate::web_folders::WebFolders;

/// The server: request shaping and CORS around the API and the web
/// clients (static files under `/web/`, ours under `/rs/web/`). Unknown
/// paths are a bare 404 (never the web client's page).
pub fn app(state: AppState, web: &WebFolders) -> Router {
    let shell = ShellState {
        route_paths: Arc::new(jf_api::api_route_paths()),
        app: state.clone(),
        proxies: Arc::default(),
    };
    let api = jf_api::api_router(state.clone());
    let routes = Router::new()
        .merge(api.clone())
        .merge(jf_web::web_router(api, &web.site))
        .merge(web_client::web_client(&web.static_files))
        .fallback(|| async { StatusCode::NOT_FOUND });
    // Layers on a router that only has a fallback run before the inner
    // router matches, so the path rewrites decide the route.
    Router::new()
        .fallback_service(routes)
        // Inside the client origin, which it reads; any path (Jellyfin's
        // `WebSocketHandlerMiddleware`).
        .layer(middleware::from_fn_with_state(
            state,
            jf_api::handle_web_socket,
        ))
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
