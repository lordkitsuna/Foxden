//! `/rs/Streaming/Settings`: how many streams the server prepares for one
//! user at a time (`streaming.toml`; `stream_limit` applies it).

use axum::Json;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ConfigStore;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::named_configuration;
use crate::rs_openapi;
use crate::rs_openapi::Access;
use crate::rs_openapi::AnswerDoc;
use crate::rs_openapi::BodyDoc;
use crate::rs_openapi::RsDoc;

/// The configuration file's name: `streaming.toml`.
const SETTINGS_KEY: &str = "streaming";

/// Streams per user when nothing is saved.
const DEFAULT_MAX_STREAMS_PER_USER: u32 = 5;

/// The descriptions of these routes (`docs/rs-openapi.json`).
pub const STREAM_LIMIT_DOCS: &[RsDoc] = &[
    RsDoc {
        method: Method::GET,
        path: "/rs/Streaming/Settings",
        summary: "How many transcodes and remuxes one user may run at a time.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The settings.",
            rs_openapi::schema::<StreamingSettingsDto>,
        )],
    },
    RsDoc {
        method: Method::POST,
        path: "/rs/Streaming/Settings",
        summary: "Sets how many transcodes and remuxes one user may run at a time.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(rs_openapi::schema::<StreamingSettingsDto>)),
        answers: &[AnswerDoc::status(204, "Saved.")],
    },
];

/// The routes.
pub const STREAM_LIMIT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/rs/Streaming/Settings",
        endpoint: |filter| routing::on(filter, settings),
    },
    ApiRoute {
        method: Method::POST,
        path: "/rs/Streaming/Settings",
        endpoint: |filter| routing::on(filter, save_settings),
    },
];

/// The settings on the wire and in `streaming.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct StreamingSettingsDto {
    /// Play sessions one user may have transcoded or remuxed by the
    /// server at once (direct plays do not count; API keys are not
    /// limited). 0: no limit. Default 5.
    pub max_streams_per_user: u32,
}

impl Default for StreamingSettingsDto {
    fn default() -> Self {
        Self {
            max_streams_per_user: DEFAULT_MAX_STREAMS_PER_USER,
        }
    }
}

/// The saved settings, or the defaults when the file cannot be read (it
/// is written with the defaults when missing).
#[must_use]
pub fn load(config: &ConfigStore) -> StreamingSettingsDto {
    config
        .named(SETTINGS_KEY, &StreamingSettingsDto::default())
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "{SETTINGS_KEY}.toml cannot be read; streams use the default limit");
            StreamingSettingsDto::default()
        })
}

/// `GET /rs/Streaming/Settings`.
async fn settings(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> Response {
    Json(load(&state.config)).into_response()
}

/// `POST /rs/Streaming/Settings` (204): applies to streams started from
/// then on.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<StreamingSettingsDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    state
        .config
        .save_named(SETTINGS_KEY, &settings)
        .map_err(named_configuration::save_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
