//! `/foxden/System/Warnings` (our extension, P36.4): the problems found at
//! startup that an administrator must see (`ServerWarnings`: a missing
//! ffmpeg), for the dashboard.

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::RequiresElevation;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::FoxdenDoc;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const SERVER_WARNINGS_DOCS: &[FoxdenDoc] = &[FoxdenDoc {
    method: Method::GET,
    path: "/foxden/System/Warnings",
    summary: "The problems found at startup that an administrator must fix, oldest first.",
    access: Access::Administrator,
    query: &[],
    body: None,
    answers: &[AnswerDoc::json(
        200,
        "The warnings, as text; none when all is well.",
        foxden_openapi::schema::<Vec<String>>,
    )],
}];

/// The warnings route.
pub const SERVER_WARNINGS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/foxden/System/Warnings",
    endpoint: |filter| routing::on(filter, warnings),
}];

/// `GET /foxden/System/Warnings`.
async fn warnings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&state.warnings.all())
}
