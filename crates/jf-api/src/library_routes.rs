//! `LibraryController` (`Jellyfin.Api/Controllers/LibraryController.cs`):
//! for now only the full library refresh.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;

use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::RequiresElevation;

/// The `/Library` routes implemented so far.
pub const LIBRARY_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::POST,
    path: "/Library/Refresh",
    endpoint: |filter| routing::on(filter, refresh),
}];

/// `POST /Library/Refresh`: scans every library and answers when done
/// (Jellyfin awaits `ValidateMediaLibrary`; scan errors are logged, not
/// returned). 204.
async fn refresh(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> Response {
    state.scans.scan_and_wait().await;
    StatusCode::NO_CONTENT.into_response()
}
