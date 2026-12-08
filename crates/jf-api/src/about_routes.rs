//! `/rs/System/About` (our extension, PLAN P15.13a): what the web
//! client's About page states: this server's version and licence, the
//! Jellyfin release it speaks for, and the JPEG XL backend it was built
//! with (ADR 0008), with a source link when that backend's licence asks
//! for one (AGPL-3.0's network clause). Anonymous, like the source offer
//! it carries.

use axum::http::Method;
use axum::response::Response;
use axum::routing;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::Negotiation;

/// The about route.
pub const ABOUT_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/rs/System/About",
    endpoint: |filter| routing::on(filter, about),
}];

/// The Jellyfin release this server is compatible with.
const JELLYFIN_VERSION: &str = "10.11.11";
/// This server's licence.
const LICENCE: &str = "GPL-3.0-only";
/// Where this build's source is offered: set at build time with
/// `JF_SOURCE_URL` (docs/dev-environment.md).
const SOURCE_URL: Option<&str> = option_env!("JF_SOURCE_URL");

/// The answer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct About {
    version: &'static str,
    jellyfin_version: &'static str,
    licence: &'static str,
    source_url: Option<&'static str>,
    jpeg_xl: Option<JpegXl>,
}

/// The JPEG XL backend.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct JpegXl {
    name: &'static str,
    licence: &'static str,
    homepage: &'static str,
    /// The backend's licence asks the server to offer its source.
    source_required: bool,
}

/// `GET /rs/System/About`.
async fn about(negotiation: Negotiation) -> Result<Response, ApiError> {
    negotiation.json(&about_info())
}

fn about_info() -> About {
    let jpeg_xl = jf_images::jxl_backend().map(|backend| JpegXl {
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
            jf_images::jxl_backend().is_none(),
            "the backend when built with one: {about}"
        );
    }
}
