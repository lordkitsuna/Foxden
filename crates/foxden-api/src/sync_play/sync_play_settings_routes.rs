//! `/foxden/SyncPlay/Settings`: the server's SyncPlay settings
//! (`syncplay.toml`, ADR 0064).

use axum::Json;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_sync_play::SyncPlaySettings;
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

/// The configuration file's name: `syncplay.toml`.
const SETTINGS_KEY: &str = "syncplay";

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const SYNC_PLAY_SETTINGS_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/SyncPlay/Settings",
        summary: "How SyncPlay groups treat a member that falls behind.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The settings.",
            foxden_openapi::schema::<SyncPlaySettingsDto>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/SyncPlay/Settings",
        summary: "Sets how SyncPlay groups treat a member that falls behind, for every group.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<SyncPlaySettingsDto>)),
        answers: &[AnswerDoc::status(204, "Saved.")],
    },
];

/// The routes.
pub const SYNC_PLAY_SETTINGS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/SyncPlay/Settings",
        endpoint: |filter| routing::on(filter, settings),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/SyncPlay/Settings",
        endpoint: |filter| routing::on(filter, save_settings),
    },
];

/// The settings on the wire and in `syncplay.toml`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct SyncPlaySettingsDto {
    /// Pause the group while a member buffers or joins, as Jellyfin does
    /// (for at most a minute). Off (the default): the group plays on and
    /// that member catches up alone.
    pub wait_for_everyone: bool,
}

impl SyncPlaySettingsDto {
    #[must_use]
    pub const fn to_settings(self) -> SyncPlaySettings {
        SyncPlaySettings {
            wait_for_everyone: self.wait_for_everyone,
        }
    }
}

/// The saved settings, or the defaults when the file cannot be read (it
/// is written with the defaults when missing).
#[must_use]
pub fn load(config: &ConfigStore) -> SyncPlaySettingsDto {
    config
        .named(SETTINGS_KEY, &SyncPlaySettingsDto::default())
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "{SETTINGS_KEY}.toml cannot be read; SyncPlay uses its defaults");
            SyncPlaySettingsDto::default()
        })
}

/// `GET /foxden/SyncPlay/Settings`.
async fn settings(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> Response {
    Json(load(&state.config)).into_response()
}

/// `POST /foxden/SyncPlay/Settings` (204): saved and applied to every group.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<SyncPlaySettingsDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    state
        .config
        .save_named(SETTINGS_KEY, &settings)
        .map_err(named_configuration::save_error)?;
    state
        .sync_play
        .change(&state, chrono::Utc::now(), |groups, _, _| {
            groups.set_settings(settings.to_settings());
        });
    Ok(StatusCode::NO_CONTENT.into_response())
}
