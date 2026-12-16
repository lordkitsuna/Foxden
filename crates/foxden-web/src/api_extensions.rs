//! `ApiExtensions`: a page request's extensions as foxden-server set them
//! before routing (the client origin, the base path), which pages pass on
//! to the API. The request's own extensions cannot be passed on after
//! routing: they hold the page route's path parameters, which the API
//! router would add its own to (axum extends them for nested routers), so
//! an API route's `Path` extractor would see one parameter too many.

use axum::extract::Request;
use axum::http::Extensions;
use axum::middleware::Next;
use axum::response::Response;

/// The extensions of a request below `/web/` before routing.
#[derive(Debug, Clone, Default)]
pub struct ApiExtensions(pub Extensions);

/// Middleware (inside foxden-server's request shaping, outside routing):
/// keeps a copy of a web client request's extensions.
pub async fn keep_api_extensions(mut request: Request, next: Next) -> Response {
    if request.uri().path().starts_with("/web/") {
        let snapshot = request.extensions().clone();
        request.extensions_mut().insert(ApiExtensions(snapshot));
    }
    next.run(request).await
}
