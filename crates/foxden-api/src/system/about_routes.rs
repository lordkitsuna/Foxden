//! `/foxden/System/About` (our extension, P15.13a): what the web
//! client's About page states: this server's version and licence, the
//! Jellyfin release it speaks for, and the JPEG XL backend it was built
//! with (ADR 0008), with a source link when that backend's licence asks
//! for one (AGPL-3.0's network clause). Anonymous, like the source offer
//! it carries.

use axum::http::Method;
use axum::response::Response;
use axum::routing;
use schemars::JsonSchema;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::Negotiation;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::FoxdenDoc;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const ABOUT_DOCS: &[FoxdenDoc] = &[FoxdenDoc {
    method: Method::GET,
    path: "/foxden/System/About",
    summary: "What this server is: its version and licence, the Jellyfin release it serves and its JPEG XL backend.",
    access: Access::Anonymous,
    query: &[],
    body: None,
    answers: &[AnswerDoc::json(
        200,
        "The server.",
        foxden_openapi::schema::<About>,
    )],
}];

/// The about route.
pub const ABOUT_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/foxden/System/About",
    endpoint: |filter| routing::on(filter, about),
}];

/// The Jellyfin release this server is compatible with.
const JELLYFIN_VERSION: &str = "10.11.11";
/// This server's licence.
const LICENCE: &str = "GPL-3.0-only";
/// Where this build's source is offered: set at build time with
/// `FOXDEN_SOURCE_URL` (docs/dev-environment.md).
const SOURCE_URL: Option<&str> = option_env!("FOXDEN_SOURCE_URL");

/// The answer.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct About {
    version: &'static str,
    jellyfin_version: &'static str,
    licence: &'static str,
    source_url: Option<&'static str>,
    jpeg_xl: Option<JpegXl>,
}

/// The JPEG XL backend.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct JpegXl {
    name: &'static str,
    licence: &'static str,
    homepage: &'static str,
    /// The backend's licence asks the server to offer its source.
    source_required: bool,
}

/// `GET /foxden/System/About`.
async fn about(negotiation: Negotiation) -> Result<Response, ApiError> {
    negotiation.json(&about_info())
}

fn about_info() -> About {
    let jpeg_xl = foxden_images::jxl_backend().map(|backend| JpegXl {
        name: backend.name,
        licence: backend.licence,
        homepage: backend.homepage,
        source_required: backend.network_clause,
    });
    About {
        version: env!("CARGO_PKG_VERSION"),
        jellyfin_version: JELLYFIN_VERSION,
        licence: LICENCE,
        source_url: SOURCE_URL,
        jpeg_xl,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_names_the_build() {
        let about = serde_json::to_value(about_info()).expect("serializes");
        assert_eq!(about["JellyfinVersion"], "10.11.11");
        assert_eq!(about["Licence"], "GPL-3.0-only");
        assert_eq!(
            about["JpegXl"].is_null(),
            foxden_images::jxl_backend().is_none(),
            "the backend when built with one: {about}"
        );
    }
}
