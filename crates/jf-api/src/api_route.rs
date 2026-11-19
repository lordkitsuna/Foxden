//! `ApiRoute`: one row of a router's route table. The table is the single
//! source for the axum router, case-insensitive path matching, the
//! spec-membership test and `docs/api-coverage.md`.

use axum::http::Method;
use axum::routing::MethodFilter;
use axum::routing::MethodRouter;

use crate::AppState;

/// One API operation: method, path template (axum `{param}` syntax, as in
/// the OpenAPI spec) and the handler.
/// Generic over the router state only so tests can use `()`.
#[derive(Debug, Clone)]
pub struct ApiRoute<S = AppState> {
    pub method: Method,
    pub path: &'static str,
    /// Builds the handler for `method` (e.g. `|filter| on(filter, ping)`).
    pub endpoint: fn(MethodFilter) -> MethodRouter<S>,
}

impl<S> ApiRoute<S> {
    /// The axum method router for this row.
    ///
    /// # Panics
    /// The method has no axum `MethodFilter` (only standard methods are
    /// used in route tables).
    pub fn method_router(&self) -> MethodRouter<S> {
        let filter = MethodFilter::try_from(self.method.clone())
            .expect("route tables use standard HTTP methods");
        (self.endpoint)(filter)
    }
}
