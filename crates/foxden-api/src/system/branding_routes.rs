//! `BrandingController` (`Jellyfin.Api/Controllers/BrandingController.cs`):
//! anonymous branding options and custom CSS.

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_model::generated::objects::BrandingOptionsDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Negotiation;
use crate::http::negotiation;

/// The Branding routes.
pub const BRANDING_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Branding/Configuration",
        endpoint: |filter| routing::on(filter, configuration),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Branding/Css",
        endpoint: |filter| routing::on(filter, css),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Branding/Css.css",
        endpoint: |filter| routing::on(filter, css),
    },
];

/// `GET /Branding/Configuration`: disclaimer, CSS and splash screen flag.
async fn configuration(
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let branding = state.config.branding();
    negotiation.json(&BrandingOptionsDto {
        custom_css: branding.custom_css.clone(),
        login_disclaimer: branding.login_disclaimer.clone(),
        splashscreen_enabled: branding.splashscreen_enabled,
    })
}

/// `GET /Branding/Css` and `/Branding/Css.css`: the custom CSS, or an empty
/// 200 when there is none (`CustomCss ?? string.Empty`).
async fn css(State(state): State<AppState>) -> Response {
    negotiation::css_response(
        state
            .config
            .branding()
            .custom_css
            .as_deref()
            .unwrap_or_default(),
    )
}
