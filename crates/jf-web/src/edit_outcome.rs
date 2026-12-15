//! How the item editors (images, subtitles) answer a change: back to
//! their page, with `?failed=1` when the API refused it.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::page_error::PageError;

/// The editor page's query: whether the last change failed.
#[derive(Debug, Default, Deserialize)]
pub struct Outcome {
    #[serde(default)]
    failed: Option<String>,
}

impl Outcome {
    /// Whether the last change failed.
    pub fn failed(&self) -> bool {
        self.failed.is_some()
    }
}

/// Back to the editor at `page` (below `/web/`) after a change; a
/// refused change says so, other failures are the page's.
pub fn finish(
    caller: &Caller,
    page: &str,
    result: Result<(), ApiFailure>,
) -> Result<Response, PageError> {
    match result {
        Ok(()) => Ok(back(caller, page, false)),
        Err(ApiFailure::Status(StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND)) => {
            Ok(back(caller, page, true))
        }
        Err(failure) => Err(PageError(failure)),
    }
}

/// The editor at `page`, saying the change failed when `failed`.
pub fn back(caller: &Caller, page: &str, failed: bool) -> Response {
    let query = if failed { "?failed=1" } else { "" };
    Redirect::to(&caller.base().web(&format!("{page}{query}"))).into_response()
}
