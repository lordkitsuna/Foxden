//! `/foxden/Library/Settings`: our own library scan settings
//! (`library.toml`, P23.8q), beyond Jellyfin's configuration.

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
use crate::config::named_configuration;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;

/// The configuration file's name: `library.toml`.
const SETTINGS_KEY: &str = "library";

const PATH: &str = "/foxden/Library/Settings";

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const LIBRARY_SETTINGS_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: PATH,
        summary: "Our own library scan settings.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The settings.",
            foxden_openapi::schema::<LibrarySettingsDto>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: PATH,
        summary: "Sets our own library scan settings, for the next scans.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<LibrarySettingsDto>)),
        answers: &[AnswerDoc::status(204, "Saved.")],
    },
];

/// The routes.
pub const LIBRARY_SETTINGS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: PATH,
        endpoint: |filter| routing::on(filter, settings),
    },
    ApiRoute {
        method: Method::POST,
        path: PATH,
        endpoint: |filter| routing::on(filter, save_settings),
    },
];

/// The settings on the wire and in `library.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct LibrarySettingsDto {
    /// Where an album's tracks sit in `Disc 1`, `Disc 2` (or `CD N`)
    /// folders but their tags do not tell the discs apart (all disc 1, or
    /// none), the folders number the discs; and album tags differing only
    /// by a "(Disc N)" suffix name the album once. On by default; well
    /// tagged albums are untouched. Applied as albums are scanned; turning
    /// it off restores the tags' values when the albums' metadata is
    /// refreshed (their tags read again).
    pub disc_folders: bool,
}

impl Default for LibrarySettingsDto {
    fn default() -> Self {
        Self { disc_folders: true }
    }
}

/// The saved settings, or the defaults when the file cannot be read (it
/// is written with the defaults when missing).
#[must_use]
pub fn load(config: &ConfigStore) -> LibrarySettingsDto {
    config
        .named(SETTINGS_KEY, &LibrarySettingsDto::default())
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "{SETTINGS_KEY}.toml cannot be read; scans use the defaults");
            LibrarySettingsDto::default()
        })
}

/// `GET /foxden/Library/Settings`.
async fn settings(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> Response {
    Json(load(&state.config)).into_response()
}

/// `POST /foxden/Library/Settings` (204): saved for the next scans.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<LibrarySettingsDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    state
        .config
        .save_named(SETTINGS_KEY, &settings)
        .map_err(named_configuration::save_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
