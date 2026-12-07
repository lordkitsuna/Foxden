//! `DashboardController` (`Jellyfin.Api/Controllers/DashboardController.cs`):
//! plugin configuration pages. This server runs no plugins (.NET plugins
//! cannot load here), so there are none.

use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use jf_model::generated::objects::ConfigurationPageInfo;

use crate::ApiError;
use crate::ApiRoute;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;

/// The Dashboard routes.
pub const DASHBOARD_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/web/ConfigurationPage",
        endpoint: |filter| routing::on(filter, configuration_page),
    },
    ApiRoute {
        method: Method::GET,
        path: "/web/ConfigurationPages",
        endpoint: |filter| routing::on(filter, configuration_pages),
    },
];

/// `GET /web/ConfigurationPages?enableInMainMenu=`: the plugins' pages
/// (none). The filter is still read, so a malformed value is 400.
async fn configuration_pages(
    _: Authorized<RequiresElevation>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    query.optional_bool("enableInMainMenu")?;
    negotiation.json(&Vec::<ConfigurationPageInfo>::new())
}

/// `GET /web/ConfigurationPage?name=` (anonymous): a plugin's page; with
/// no plugins, 404.
async fn configuration_page() -> ApiError {
    ApiError::Status(StatusCode::NOT_FOUND)
}
