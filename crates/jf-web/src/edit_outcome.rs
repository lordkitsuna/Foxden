//! How the item editors (images, subtitles, lyrics) answer a change:
//! back to their page, with `?failed=1` when the API refused it, or
//! `?failed=forbidden` when the user lacks a permission it needs.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::page_error::PageError;

/// `failed` of a change the API forbade.
const FORBIDDEN: &str = "forbidden";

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

    /// Whether the last change needed a permission the user lacks.
    pub fn forbidden(&self) -> bool {
        self.failed.as_deref() == Some(FORBIDDEN)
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
        Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => Ok(redirect(caller, page, FORBIDDEN)),
        Err(failure) => Err(PageError(failure)),
    }
}

/// The editor at `page`, saying the change failed when `failed`.
pub fn back(caller: &Caller, page: &str, failed: bool) -> Response {
    if failed {
        redirect(caller, page, "1")
    } else {
        Redirect::to(&caller.base().web(page)).into_response()
    }
}

/// The editor at `page` with `?failed=<failed>`.
fn redirect(caller: &Caller, page: &str, failed: &str) -> Response {
    Redirect::to(&caller.base().web(&format!("{page}?failed={failed}"))).into_response()
}
