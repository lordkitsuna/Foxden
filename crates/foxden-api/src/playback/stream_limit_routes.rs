//! `/foxden/Streaming/Settings`: how many streams the server prepares for one
//! user at a time (`streaming.toml`; `stream_limit` applies it).

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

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

/// The configuration file's name: `streaming.toml`.
const SETTINGS_KEY: &str = "streaming";

/// Streams per user when nothing is saved.
const DEFAULT_MAX_STREAMS_PER_USER: u32 = 5;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const STREAM_LIMIT_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Streaming/Settings",
        summary: "How many transcodes and remuxes one user may run at a time.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The settings.",
            foxden_openapi::schema::<StreamingSettingsDto>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Streaming/Settings",
        summary: "Sets how many transcodes and remuxes one user may run at a time.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(
            foxden_openapi::schema::<StreamingSettingsDto>,
        )),
        answers: &[AnswerDoc::status(204, "Saved.")],
    },
];

/// The routes.
pub const STREAM_LIMIT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Streaming/Settings",
        endpoint: |filter| routing::on(filter, settings),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Streaming/Settings",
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

/// `streaming.toml` as last read: the stream limit reads the settings
/// for every segment request. A reading is kept for `SETTINGS_KEPT`, or
/// until a save, so a file edited by hand applies within seconds.
#[derive(Debug, Default)]
pub struct StreamingSettingsCache {
    last: Mutex<CachedSettings>,
}

#[derive(Debug, Default)]
struct CachedSettings {
    /// Counts saves: a reading begun before one is not kept.
    saves: u64,
    reading: Option<SettingsReading>,
}

#[derive(Debug, Clone, Copy)]
struct SettingsReading {
    settings: StreamingSettingsDto,
    read: Instant,
}

/// How long a reading of `streaming.toml` is used.
const SETTINGS_KEPT: Duration = Duration::from_secs(5);

impl StreamingSettingsCache {
    fn lock(&self) -> MutexGuard<'_, CachedSettings> {
        self.last
            .lock()
            .expect("no code panics while holding the streaming settings")
    }

    /// The reading made since `now` less `SETTINGS_KEPT`, if any.
    fn fresh(&self, now: Instant) -> Option<StreamingSettingsDto> {
        self.lock()
            .reading
            .filter(|reading| now.saturating_duration_since(reading.read) < SETTINGS_KEPT)
            .map(|reading| reading.settings)
    }

    /// The saves counted so far.
    fn saves(&self) -> u64 {
        self.lock().saves
    }

    /// Keeps `settings`, read at `read`, unless a save came after
    /// `saves_before`.
    fn keep(&self, saves_before: u64, settings: StreamingSettingsDto, read: Instant) {
        let mut cached = self.lock();
        if cached.saves == saves_before {
            cached.reading = Some(SettingsReading { settings, read });
        }
    }

    /// Forgets the reading: the file was saved.
    fn saved(&self) {
        let mut cached = self.lock();
        cached.saves += 1;
        cached.reading = None;
    }
}

/// The saved settings, or the defaults when the file cannot be read (it
/// is written with the defaults when missing); a recent reading is used
/// again (`StreamingSettingsCache`).
#[must_use]
pub fn load(state: &AppState) -> StreamingSettingsDto {
    let cache = &state.media.streaming_settings;
    let now = Instant::now();
    if let Some(settings) = cache.fresh(now) {
        return settings;
    }
    let saves = cache.saves();
    let settings = read(&state.config);
    cache.keep(saves, settings, now);
    settings
}

/// `streaming.toml` read now.
fn read(config: &ConfigStore) -> StreamingSettingsDto {
    config
        .named(SETTINGS_KEY, &StreamingSettingsDto::default())
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "{SETTINGS_KEY}.toml cannot be read; streams use the default limit");
            StreamingSettingsDto::default()
        })
}

/// `GET /foxden/Streaming/Settings`: the file as it is now.
async fn settings(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> Response {
    Json(read(&state.config)).into_response()
}

/// `POST /foxden/Streaming/Settings` (204): applies to streams started from
/// then on.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<StreamingSettingsDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    let saved = state.config.save_named(SETTINGS_KEY, &settings);
    // Forgotten even when the write failed part way.
    state.media.streaming_settings.saved();
    saved.map_err(named_configuration::save_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::SETTINGS_KEPT;
    use super::StreamingSettingsCache;
    use super::StreamingSettingsDto;

    #[test]
    fn readings_are_kept_a_while_and_forgotten_on_saves() {
        let cache = StreamingSettingsCache::default();
        let start = Instant::now();
        assert_eq!(cache.fresh(start), None, "nothing read yet");
        let one = StreamingSettingsDto {
            max_streams_per_user: 1,
        };
        cache.keep(cache.saves(), one, start);
        assert_eq!(
            cache.fresh(start + Duration::from_secs(1)),
            Some(one),
            "used again"
        );
        assert_eq!(cache.fresh(start + SETTINGS_KEPT), None, "too old");
        let before = cache.saves();
        cache.saved();
        assert_eq!(cache.fresh(start), None, "forgotten on a save");
        cache.keep(before, one, start);
        assert_eq!(
            cache.fresh(start),
            None,
            "a reading begun before the save is not kept"
        );
    }
}
