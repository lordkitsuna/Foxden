//! `PageError`: why a page could not be shown, as a response: back to the
//! sign-in page without a valid token (`NeedsSignIn`), else a short error
//! page.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::api_client::ApiFailure;

/// Marks a response the web router turns into a redirect to the sign-in
/// page (it knows the base URL).
#[derive(Debug, Clone, Copy)]
pub struct NeedsSignIn;

/// A page that failed.
#[derive(Debug)]
pub struct PageError(pub ApiFailure);

impl From<ApiFailure> for PageError {
    fn from(failure: ApiFailure) -> Self {
        Self(failure)
    }
}

impl IntoResponse for PageError {
    fn into_response(self) -> Response {
        match self.0 {
            ApiFailure::Unauthorized => {
                let mut response = StatusCode::UNAUTHORIZED.into_response();
                response.extensions_mut().insert(NeedsSignIn);
                response
            }
            ApiFailure::Status(StatusCode::NOT_FOUND) => {
                (StatusCode::NOT_FOUND, "Not found").into_response()
            }
            ApiFailure::Status(StatusCode::FORBIDDEN) => {
                (StatusCode::FORBIDDEN, "Forbidden").into_response()
            }
            failure => {
                tracing::warn!("Web page failed: {failure}");
                (
                    StatusCode::BAD_GATEWAY,
                    "The server could not answer this page.",
                )
                    .into_response()
            }
        }
    }
}
