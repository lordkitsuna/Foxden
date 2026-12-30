//! `api_router`: the API's routes, built from the route tables.

use std::collections::HashMap;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::middleware;
use axum::response::IntoResponse;
use axum::routing;

use crate::ApiRoute;
use crate::AppState;
use crate::RoutePaths;
use crate::config::configuration_routes::CONFIGURATION_ROUTES;
use crate::config::configuration_routes::HIDDEN_CONFIGURATION_ROUTES;
use crate::denkeeper::denkeeper_episode_routes::DENKEEPER_EPISODE_DOCS;
use crate::denkeeper::denkeeper_episode_routes::DENKEEPER_EPISODE_ROUTES;
use crate::denkeeper::denkeeper_routes::DENKEEPER_DOCS;
use crate::denkeeper::denkeeper_routes::DENKEEPER_ROUTES;
use crate::denkeeper::denkeeper_search_routes::DENKEEPER_SEARCH_DOCS;
use crate::denkeeper::denkeeper_search_routes::DENKEEPER_SEARCH_ROUTES;
use crate::events::activity_log_routes::ACTIVITY_LOG_ROUTES;
use crate::events::event_feed_routes::EVENT_FEED_DOCS;
use crate::events::event_feed_routes::EVENT_FEED_ROUTES;
use crate::events::webhook_routes::WEBHOOK_DOCS;
use crate::events::webhook_routes::WEBHOOK_ROUTES;
use crate::hls::dynamic_hls_routes::DYNAMIC_HLS_ROUTES;
use crate::hls::hls_segment_routes::HLS_SEGMENT_ROUTES;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::images::by_name_image_routes::BY_NAME_IMAGE_ROUTES;
use crate::images::image_routes::IMAGE_ROUTES;
use crate::images::item_image_edit_routes::ITEM_IMAGE_EDIT_ROUTES;
use crate::images::remote_image_routes::REMOTE_IMAGE_ROUTES;
use crate::images::splashscreen_routes::SPLASHSCREEN_ROUTES;
use crate::images::trickplay_routes::TRICKPLAY_ROUTES;
use crate::images::user_image_routes::HIDDEN_USER_IMAGE_ROUTES;
use crate::images::user_image_routes::USER_IMAGE_ROUTES;
use crate::items::by_name_routes::BY_NAME_ROUTES;
use crate::items::channels_routes::CHANNELS_ROUTES;
use crate::items::collection_routes::COLLECTION_ROUTES;
use crate::items::filters_routes::FILTERS_ROUTES;
use crate::items::instant_mix_routes::INSTANT_MIX_ROUTES;
use crate::items::item_file_routes::ITEM_FILE_ROUTES;
use crate::items::item_user_data_routes::HIDDEN_ITEM_USER_DATA_ROUTES;
use crate::items::item_user_data_routes::ITEM_USER_DATA_ROUTES;
use crate::items::items_routes::HIDDEN_ITEMS_ROUTES;
use crate::items::items_routes::ITEMS_ROUTES;
use crate::items::items_routes::TRAILERS_ROUTES;
use crate::items::latest_routes::HIDDEN_LATEST_ROUTES;
use crate::items::latest_routes::LATEST_ROUTES;
use crate::items::live_tv_routes::LIVE_TV_ROUTES;
use crate::items::live_tv_setup_routes::LIVE_TV_SETUP_ROUTES;
use crate::items::lyrics_routes::LYRICS_ROUTES;
use crate::items::media_segments_routes::MEDIA_SEGMENTS_ROUTES;
use crate::items::movies_routes::MOVIES_ROUTES;
use crate::items::next_up_routes::NEXT_UP_ROUTES;
use crate::items::played_items_routes::HIDDEN_PLAYED_ITEMS_ROUTES;
use crate::items::played_items_routes::PLAYED_ITEMS_ROUTES;
use crate::items::playlist_item_routes::PLAYLIST_ITEM_ROUTES;
use crate::items::playlist_routes::PLAYLIST_ROUTES;
use crate::items::resume_routes::HIDDEN_RESUME_ROUTES;
use crate::items::resume_routes::RESUME_ROUTES;
use crate::items::search_routes::SEARCH_ROUTES;
use crate::items::similar_items_routes::SIMILAR_ITEMS_ROUTES;
use crate::items::suggestions_routes::HIDDEN_SUGGESTIONS_ROUTES;
use crate::items::suggestions_routes::SUGGESTIONS_ROUTES;
use crate::items::theme_media_routes::THEME_MEDIA_ROUTES;
use crate::items::tv_shows_routes::TV_SHOWS_ROUTES;
use crate::items::user_library_routes::HIDDEN_USER_LIBRARY_ROUTES;
use crate::items::user_library_routes::USER_LIBRARY_ROUTES;
use crate::items::user_views_routes::HIDDEN_USER_VIEWS_ROUTES;
use crate::items::user_views_routes::USER_VIEWS_ROUTES;
use crate::items::video_version_routes::VIDEO_VERSION_ROUTES;
use crate::items::years_routes::YEARS_ROUTES;
use crate::library::item_delete_routes::ITEM_DELETE_ROUTES;
use crate::library::item_lookup_routes::ITEM_LOOKUP_ROUTES;
use crate::library::item_refresh_routes::ITEM_REFRESH_ROUTES;
use crate::library::item_update_routes::ITEM_UPDATE_ROUTES;
use crate::library::library_options_info_routes::LIBRARY_OPTIONS_INFO_ROUTES;
use crate::library::library_routes::LIBRARY_ROUTES;
use crate::library::library_settings_routes::LIBRARY_SETTINGS_DOCS;
use crate::library::library_settings_routes::LIBRARY_SETTINGS_ROUTES;
use crate::library::library_structure_routes::LIBRARY_STRUCTURE_ROUTES;
use crate::library::library_update_routes::LIBRARY_UPDATE_ROUTES;
use crate::library::unmatched_report_routes::UNMATCHED_REPORT_DOCS;
use crate::library::unmatched_report_routes::UNMATCHED_REPORT_ROUTES;
use crate::playback::device_override_routes::DEVICE_OVERRIDE_DOCS;
use crate::playback::device_override_routes::DEVICE_OVERRIDE_ROUTES;
use crate::playback::learned_limit_routes::LEARNED_LIMIT_DOCS;
use crate::playback::learned_limit_routes::LEARNED_LIMIT_ROUTES;
use crate::playback::media_info_routes::MEDIA_INFO_ROUTES;
use crate::playback::playback_decision_routes::PLAYBACK_DECISION_DOCS;
use crate::playback::playback_decision_routes::PLAYBACK_DECISION_ROUTES;
use crate::playback::playback_report_routes::HIDDEN_PLAYBACK_REPORT_ROUTES;
use crate::playback::playback_report_routes::PLAYBACK_REPORT_ROUTES;
use crate::playback::stereo_downmix_routes::STEREO_DOWNMIX_DOCS;
use crate::playback::stereo_downmix_routes::STEREO_DOWNMIX_ROUTES;
use crate::playback::stream_limit_routes::STREAM_LIMIT_DOCS;
use crate::playback::stream_limit_routes::STREAM_LIMIT_ROUTES;
use crate::playback::stream_routes::STREAM_ROUTES;
use crate::playback::universal_audio_routes::UNIVERSAL_AUDIO_ROUTES;
use crate::rustpiped::rustpiped_routes::RUSTPIPED_DOCS;
use crate::rustpiped::rustpiped_routes::RUSTPIPED_ROUTES;
use crate::sessions::device_routes::DEVICE_ROUTES;
use crate::sessions::session_control_routes::SESSION_CONTROL_ROUTES;
use crate::sessions::session_routes::SESSION_ROUTES;
use crate::subtitles::attachment_routes::ATTACHMENT_ROUTES;
use crate::subtitles::subtitle_admin_routes::SUBTITLE_ADMIN_ROUTES;
use crate::subtitles::subtitle_edit_routes::SUBTITLE_EDIT_ROUTES;
use crate::subtitles::subtitle_routes::SUBTITLE_ROUTES;
use crate::sync_play::guest_gate;
use crate::sync_play::guest_link_routes::GUEST_LINK_DOCS;
use crate::sync_play::guest_link_routes::GUEST_LINK_ROUTES;
use crate::sync_play::sync_play_request_routes::SYNC_PLAY_REQUEST_ROUTES;
use crate::sync_play::sync_play_routes::SYNC_PLAY_ROUTES;
use crate::sync_play::sync_play_settings_routes::SYNC_PLAY_SETTINGS_DOCS;
use crate::sync_play::sync_play_settings_routes::SYNC_PLAY_SETTINGS_ROUTES;
use crate::system::about_routes::ABOUT_DOCS;
use crate::system::about_routes::ABOUT_ROUTES;
use crate::system::backup_routes::BACKUP_ROUTES;
use crate::system::branding_routes::BRANDING_ROUTES;
use crate::system::client_log_routes::CLIENT_LOG_ROUTES;
use crate::system::dashboard_routes::DASHBOARD_ROUTES;
use crate::system::environment_routes::ENVIRONMENT_ROUTES;
use crate::system::localization_routes::LOCALIZATION_ROUTES;
use crate::system::package_routes::PACKAGE_ROUTES;
use crate::system::plugin_registration_routes::PLUGIN_REGISTRATION_DOCS;
use crate::system::plugin_registration_routes::PLUGIN_REGISTRATION_ROUTES;
use crate::system::plugin_routes::PLUGIN_ROUTES;
use crate::system::server_warnings_routes::SERVER_WARNINGS_DOCS;
use crate::system::server_warnings_routes::SERVER_WARNINGS_ROUTES;
use crate::system::startup_routes::STARTUP_ROUTES;
use crate::system::storage_routes::STORAGE_DOCS;
use crate::system::storage_routes::STORAGE_ROUTES;
use crate::system::system_admin_routes::SYSTEM_ADMIN_ROUTES;
use crate::system::system_routes::SYSTEM_ROUTES;
use crate::tasks::scheduled_tasks_routes::SCHEDULED_TASKS_ROUTES;
use crate::users::api_key_routes::API_KEY_ROUTES;
use crate::users::display_preferences_routes::DISPLAY_PREFERENCES_ROUTES;
use crate::users::equalizer_routes::EQUALIZER_DOCS;
use crate::users::equalizer_routes::EQUALIZER_ROUTES;
use crate::users::forgot_password_routes::FORGOT_PASSWORD_ROUTES;
use crate::users::hidden_resume_routes::HIDDEN_ITEM_DOCS;
use crate::users::hidden_resume_routes::HIDDEN_ITEM_ROUTES;
use crate::users::library_track_defaults_routes::LIBRARY_TRACK_DEFAULTS_DOCS;
use crate::users::library_track_defaults_routes::LIBRARY_TRACK_DEFAULTS_ROUTES;
use crate::users::oidc_sign_in_routes::OIDC_SIGN_IN_DOCS;
use crate::users::oidc_sign_in_routes::OIDC_SIGN_IN_ROUTES;
use crate::users::quick_connect_routes::HIDDEN_QUICK_CONNECT_ROUTES;
use crate::users::quick_connect_routes::QUICK_CONNECT_ROUTES;
use crate::users::sign_in_provider_routes::SIGN_IN_PROVIDER_DOCS;
use crate::users::sign_in_provider_routes::SIGN_IN_PROVIDER_ROUTES;
use crate::users::tracked_series_routes::TRACKED_SERIES_DOCS;
use crate::users::tracked_series_routes::TRACKED_SERIES_ROUTES;
use crate::users::user_admin_routes::USER_ADMIN_ROUTES;
use crate::users::user_identity_routes::USER_IDENTITY_DOCS;
use crate::users::user_identity_routes::USER_IDENTITY_ROUTES;
use crate::users::user_routes::HIDDEN_USER_ROUTES;
use crate::users::user_routes::USER_ROUTES;
use crate::users::user_update_routes::HIDDEN_USER_UPDATE_ROUTES;
use crate::users::user_update_routes::USER_UPDATE_ROUTES;

/// Every route table, one per controller module. Rows are added as the
/// endpoints are implemented; tests check each against the OpenAPI spec.
pub const ROUTE_TABLES: &[&[ApiRoute]] = &[
    API_KEY_ROUTES,
    ATTACHMENT_ROUTES,
    TRICKPLAY_ROUTES,
    BACKUP_ROUTES,
    BRANDING_ROUTES,
    CHANNELS_ROUTES,
    CLIENT_LOG_ROUTES,
    CONFIGURATION_ROUTES,
    DASHBOARD_ROUTES,
    ENVIRONMENT_ROUTES,
    FORGOT_PASSWORD_ROUTES,
    LIVE_TV_ROUTES,
    LIVE_TV_SETUP_ROUTES,
    BY_NAME_IMAGE_ROUTES,
    BY_NAME_ROUTES,
    DEVICE_ROUTES,
    DYNAMIC_HLS_ROUTES,
    FILTERS_ROUTES,
    HLS_SEGMENT_ROUTES,
    SUBTITLE_ROUTES,
    SUBTITLE_ADMIN_ROUTES,
    SUBTITLE_EDIT_ROUTES,
    LYRICS_ROUTES,
    IMAGE_ROUTES,
    REMOTE_IMAGE_ROUTES,
    ITEM_IMAGE_EDIT_ROUTES,
    ITEM_LOOKUP_ROUTES,
    ITEM_REFRESH_ROUTES,
    ITEM_UPDATE_ROUTES,
    INSTANT_MIX_ROUTES,
    DISPLAY_PREFERENCES_ROUTES,
    ITEMS_ROUTES,
    ITEM_USER_DATA_ROUTES,
    PLAYED_ITEMS_ROUTES,
    PLAYBACK_REPORT_ROUTES,
    PLAYLIST_ROUTES,
    PLAYLIST_ITEM_ROUTES,
    PLUGIN_ROUTES,
    PACKAGE_ROUTES,
    COLLECTION_ROUTES,
    LATEST_ROUTES,
    LIBRARY_ROUTES,
    LIBRARY_OPTIONS_INFO_ROUTES,
    LIBRARY_UPDATE_ROUTES,
    SYNC_PLAY_ROUTES,
    SYNC_PLAY_REQUEST_ROUTES,
    ITEM_DELETE_ROUTES,
    LIBRARY_STRUCTURE_ROUTES,
    LOCALIZATION_ROUTES,
    MEDIA_INFO_ROUTES,
    MEDIA_SEGMENTS_ROUTES,
    MOVIES_ROUTES,
    NEXT_UP_ROUTES,
    QUICK_CONNECT_ROUTES,
    RESUME_ROUTES,
    SEARCH_ROUTES,
    SESSION_ROUTES,
    SESSION_CONTROL_ROUTES,
    SCHEDULED_TASKS_ROUTES,
    ACTIVITY_LOG_ROUTES,
    SPLASHSCREEN_ROUTES,
    STARTUP_ROUTES,
    STREAM_ROUTES,
    UNIVERSAL_AUDIO_ROUTES,
    ITEM_FILE_ROUTES,
    SIMILAR_ITEMS_ROUTES,
    THEME_MEDIA_ROUTES,
    SUGGESTIONS_ROUTES,
    SYSTEM_ROUTES,
    SYSTEM_ADMIN_ROUTES,
    TRAILERS_ROUTES,
    TV_SHOWS_ROUTES,
    USER_ROUTES,
    USER_ADMIN_ROUTES,
    USER_IMAGE_ROUTES,
    USER_LIBRARY_ROUTES,
    USER_UPDATE_ROUTES,
    USER_VIEWS_ROUTES,
    VIDEO_VERSION_ROUTES,
    YEARS_ROUTES,
];

/// Routes Jellyfin serves but leaves out of its spec
/// (`ApiExplorerSettings(IgnoreApi = true)`, mostly obsolete variants).
/// Mounted like the others; not counted as spec coverage.
pub const HIDDEN_ROUTE_TABLES: &[&[ApiRoute]] = &[
    HIDDEN_ITEMS_ROUTES,
    HIDDEN_CONFIGURATION_ROUTES,
    HIDDEN_ITEM_USER_DATA_ROUTES,
    HIDDEN_PLAYED_ITEMS_ROUTES,
    HIDDEN_PLAYBACK_REPORT_ROUTES,
    HIDDEN_LATEST_ROUTES,
    HIDDEN_QUICK_CONNECT_ROUTES,
    HIDDEN_RESUME_ROUTES,
    HIDDEN_SUGGESTIONS_ROUTES,
    HIDDEN_USER_LIBRARY_ROUTES,
    HIDDEN_USER_ROUTES,
    HIDDEN_USER_UPDATE_ROUTES,
    HIDDEN_USER_VIEWS_ROUTES,
    HIDDEN_USER_IMAGE_ROUTES,
];

/// Our extensions (ADR 0005): routes under `/foxden/`, outside Jellyfin's spec
/// and its coverage.
pub const FOXDEN_ROUTE_TABLES: &[&[ApiRoute]] = &[
    DEVICE_OVERRIDE_ROUTES,
    LEARNED_LIMIT_ROUTES,
    PLAYBACK_DECISION_ROUTES,
    STEREO_DOWNMIX_ROUTES,
    UNMATCHED_REPORT_ROUTES,
    HIDDEN_ITEM_ROUTES,
    TRACKED_SERIES_ROUTES,
    LIBRARY_TRACK_DEFAULTS_ROUTES,
    EQUALIZER_ROUTES,
    ABOUT_ROUTES,
    SERVER_WARNINGS_ROUTES,
    EVENT_FEED_ROUTES,
    WEBHOOK_ROUTES,
    SIGN_IN_PROVIDER_ROUTES,
    OIDC_SIGN_IN_ROUTES,
    USER_IDENTITY_ROUTES,
    RUSTPIPED_ROUTES,
    DENKEEPER_ROUTES,
    DENKEEPER_EPISODE_ROUTES,
    DENKEEPER_SEARCH_ROUTES,
    SYNC_PLAY_SETTINGS_ROUTES,
    LIBRARY_SETTINGS_ROUTES,
    STREAM_LIMIT_ROUTES,
    STORAGE_ROUTES,
    GUEST_LINK_ROUTES,
    PLUGIN_REGISTRATION_ROUTES,
];

/// The descriptions of the `/foxden/` routes (`docs/foxden-openapi.json`), one
/// table per route table above.
pub const FOXDEN_DOC_TABLES: &[&[FoxdenDoc]] = &[
    DEVICE_OVERRIDE_DOCS,
    LEARNED_LIMIT_DOCS,
    PLAYBACK_DECISION_DOCS,
    STEREO_DOWNMIX_DOCS,
    UNMATCHED_REPORT_DOCS,
    HIDDEN_ITEM_DOCS,
    TRACKED_SERIES_DOCS,
    LIBRARY_TRACK_DEFAULTS_DOCS,
    EQUALIZER_DOCS,
    ABOUT_DOCS,
    SERVER_WARNINGS_DOCS,
    EVENT_FEED_DOCS,
    WEBHOOK_DOCS,
    SIGN_IN_PROVIDER_DOCS,
    OIDC_SIGN_IN_DOCS,
    USER_IDENTITY_DOCS,
    RUSTPIPED_DOCS,
    DENKEEPER_DOCS,
    DENKEEPER_EPISODE_DOCS,
    DENKEEPER_SEARCH_DOCS,
    SYNC_PLAY_SETTINGS_DOCS,
    LIBRARY_SETTINGS_DOCS,
    STREAM_LIMIT_DOCS,
    STORAGE_DOCS,
    GUEST_LINK_DOCS,
    PLUGIN_REGISTRATION_DOCS,
];

/// Paths served outside the API spec (ASP.NET infrastructure).
const INFRASTRUCTURE_PATHS: &[&str] = &["/health"];

/// Every API route row.
pub fn api_routes() -> impl Iterator<Item = &'static ApiRoute> {
    ROUTE_TABLES.iter().flat_map(|table| table.iter())
}

/// Every hidden route row.
pub fn hidden_routes() -> impl Iterator<Item = &'static ApiRoute> {
    HIDDEN_ROUTE_TABLES.iter().flat_map(|table| table.iter())
}

/// Every `/foxden/` route row.
pub fn foxden_routes() -> impl Iterator<Item = &'static ApiRoute> {
    FOXDEN_ROUTE_TABLES.iter().flat_map(|table| table.iter())
}

/// The API routes with their state.
pub fn api_router(state: AppState) -> Router {
    router_from(api_routes().chain(hidden_routes()).chain(foxden_routes()))
        .route("/health", routing::get(health))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            guest_gate::guest_gate,
        ))
        .layer(DefaultBodyLimit::max(DEFAULT_BODY_LIMIT))
        .with_state(state)
}

/// The largest request body a handler reads whole, unless
/// [`BODY_LIMITS`] gives its route another. Jellyfin keeps Kestrel's
/// 30 MB for every route; a body is held whole and a JSON one parsed
/// into a tree many times its size, so most routes get far less (audit,
/// 2026-12-25). Handlers with a limit of their own (client logs) keep it.
const DEFAULT_BODY_LIMIT: usize = 1024 * 1024;

/// Routes anyone may call (signing in, the setup wizard): their bodies
/// are a few fields, and they are read before any throttle runs.
const ANONYMOUS_BODY_LIMIT: usize = 64 * 1024;

/// JSON documents that can grow past the default: device profiles,
/// play queues, configurations, an item's metadata.
const DOCUMENT_BODY_LIMIT: usize = 4 * 1024 * 1024;

/// Uploads (images as base64, subtitles, lyrics): Kestrel's
/// `MaxRequestBodySize` default, which Jellyfin keeps (axum's own 2 MB
/// refused a 1.5 MB image uploaded as base64).
const UPLOAD_BODY_LIMIT: usize = 30_000_000;

/// A route whose body limit is not [`DEFAULT_BODY_LIMIT`].
struct BodyLimit {
    method: Method,
    /// The route table's path template.
    path: &'static str,
    limit: usize,
}

impl BodyLimit {
    const fn new(method: Method, path: &'static str, limit: usize) -> Self {
        Self {
            method,
            path,
            limit,
        }
    }
}

/// The routes with a body limit of their own (a test checks each is a
/// route row).
const BODY_LIMITS: &[BodyLimit] = &[
    // Anonymous.
    BodyLimit::new(
        Method::POST,
        "/Users/AuthenticateByName",
        ANONYMOUS_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/Users/{userId}/Authenticate",
        ANONYMOUS_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/Users/AuthenticateWithQuickConnect",
        ANONYMOUS_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/QuickConnect/Initiate", ANONYMOUS_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Users/ForgotPassword", ANONYMOUS_BODY_LIMIT),
    BodyLimit::new(
        Method::POST,
        "/Users/ForgotPassword/Pin",
        ANONYMOUS_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/Startup/Complete", ANONYMOUS_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Startup/Configuration", ANONYMOUS_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Startup/RemoteAccess", ANONYMOUS_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Startup/User", ANONYMOUS_BODY_LIMIT),
    BodyLimit::new(
        Method::POST,
        "/foxden/SignIn/Oidc/{providerId}/Start",
        ANONYMOUS_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/foxden/SignIn/Oidc/Finish",
        ANONYMOUS_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/foxden/SyncPlay/GuestLinks/{code}/Guests",
        ANONYMOUS_BODY_LIMIT,
    ),
    // Documents.
    BodyLimit::new(
        Method::POST,
        "/Sessions/Capabilities/Full",
        DOCUMENT_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/Items/{itemId}/PlaybackInfo",
        DOCUMENT_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/LiveStreams/Open", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Sessions/Playing", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(
        Method::POST,
        "/Sessions/Playing/Progress",
        DOCUMENT_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/Sessions/Playing/Stopped",
        DOCUMENT_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/SyncPlay/SetNewQueue", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/SyncPlay/Queue", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Playlists", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Playlists/{playlistId}", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(Method::POST, "/Items/{itemId}", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(
        Method::POST,
        "/DisplayPreferences/{displayPreferencesId}",
        DOCUMENT_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/System/Configuration", DOCUMENT_BODY_LIMIT),
    BodyLimit::new(
        Method::POST,
        "/System/Configuration/{key}",
        DOCUMENT_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/System/Configuration/Branding",
        DOCUMENT_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/Plugins/{pluginId}/Configuration",
        DOCUMENT_BODY_LIMIT,
    ),
    // Uploads.
    BodyLimit::new(
        Method::POST,
        "/Items/{itemId}/Images/{imageType}",
        UPLOAD_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/Items/{itemId}/Images/{imageType}/{imageIndex}",
        UPLOAD_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/UserImage", UPLOAD_BODY_LIMIT),
    BodyLimit::new(
        Method::POST,
        "/Users/{userId}/Images/{imageType}",
        UPLOAD_BODY_LIMIT,
    ),
    BodyLimit::new(
        Method::POST,
        "/Users/{userId}/Images/{imageType}/{imageIndex}",
        UPLOAD_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/Branding/Splashscreen", UPLOAD_BODY_LIMIT),
    BodyLimit::new(
        Method::POST,
        "/Videos/{itemId}/Subtitles",
        UPLOAD_BODY_LIMIT,
    ),
    BodyLimit::new(Method::POST, "/Audio/{itemId}/Lyrics", UPLOAD_BODY_LIMIT),
    // Up to 1 MiB; a larger image is the route's own 400, not a 413.
    BodyLimit::new(
        Method::POST,
        "/foxden/Plugins/{pluginId}/Image",
        DOCUMENT_BODY_LIMIT,
    ),
];

/// The body limit [`BODY_LIMITS`] gives the route row `method` `path`.
fn body_limit(method: &Method, path: &str) -> Option<usize> {
    let mut found = None;
    for row in BODY_LIMITS {
        if row.method == *method && row.path == path {
            found = Some(row.limit);
        }
    }
    found
}

/// `routes` (several methods on one path are merged), each with its body
/// limit from [`BODY_LIMITS`]. Rows
/// whose paths differ only in parameter names (Jellyfin's
/// `.../RemoteSearch/Subtitles/{language}` for GET and `{subtitleId}` for
/// POST) are mounted under the first row's names, as the router allows
/// one name per position; their handlers read parameters by position.
fn router_from<'a, S>(routes: impl Iterator<Item = &'a ApiRoute<S>>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    let mut router = Router::new();
    let mut mounted: HashMap<String, String> = HashMap::new();
    for route in routes {
        let path = route.mount_path();
        let path = mounted.entry(path_shape(&path)).or_insert(path).clone();
        let mut endpoint = route.method_router();
        if let Some(limit) = body_limit(&route.method, route.path) {
            // Inside the router's default, so it decides.
            endpoint = endpoint.layer(DefaultBodyLimit::max(limit));
        }
        router = router.route(&path, endpoint);
    }
    router
}

/// `path` with every parameter name left out (`/Items/{}`).
pub(crate) fn path_shape(path: &str) -> String {
    let mut shape = String::with_capacity(path.len());
    let mut in_parameter = false;
    for character in path.chars() {
        match character {
            '{' => {
                in_parameter = true;
                shape.push('{');
            }
            '}' => {
                in_parameter = false;
                shape.push('}');
            }
            _ if in_parameter => {}
            _ => shape.push(character),
        }
    }
    shape
}

/// The path templates of every route, for case-insensitive matching.
#[must_use]
pub fn api_route_paths() -> RoutePaths {
    let api = api_routes()
        .chain(hidden_routes())
        .chain(foxden_routes())
        .map(|route| route.path);
    RoutePaths::new(INFRASTRUCTURE_PATHS.iter().copied().chain(api))
}

/// ASP.NET's health check as Jellyfin sets it up: `Healthy` while the
/// database answers, else `Unhealthy` with 503 (so container health
/// checks and monitors see a server that cannot work), never cached.
async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let (status, text) = match state.database.check_connection().await {
        Ok(()) => (StatusCode::OK, "Healthy"),
        Err(error) => {
            tracing::warn!(%error, "health check: the database does not answer");
            (StatusCode::SERVICE_UNAVAILABLE, "Unhealthy")
        }
    };
    let headers = [
        (header::CONTENT_TYPE, "text/plain"),
        (header::CACHE_CONTROL, "no-store, no-cache"),
        (header::PRAGMA, "no-cache"),
        (header::EXPIRES, "Thu, 01 Jan 1970 00:00:00 GMT"),
    ];
    (status, headers, text)
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Method;
    use axum::http::Request;
    use axum::http::StatusCode;
    use axum::routing::on;
    use tower::ServiceExt;

    use super::*;

    async fn one() -> &'static str {
        "one"
    }

    async fn two() -> &'static str {
        "two"
    }

    const SAMPLE: &[ApiRoute<()>] = &[
        ApiRoute {
            method: Method::GET,
            path: "/Sample/{id}",
            endpoint: |filter| on(filter, one),
        },
        ApiRoute {
            method: Method::POST,
            path: "/Sample/{id}",
            endpoint: |filter| on(filter, two),
        },
    ];

    #[test]
    fn every_body_limit_names_a_route() {
        for row in BODY_LIMITS {
            let found = api_routes()
                .chain(hidden_routes())
                .chain(foxden_routes())
                .any(|route| route.method == row.method && route.path == row.path);
            assert!(found, "no route row for {} {}", row.method, row.path);
        }
    }

    async fn length(body: axum::body::Bytes) -> String {
        body.len().to_string()
    }

    const LIMITED: &[ApiRoute<()>] = &[
        ApiRoute {
            method: Method::POST,
            path: "/Users/AuthenticateByName",
            endpoint: |filter| on(filter, length),
        },
        ApiRoute {
            method: Method::POST,
            path: "/UserImage",
            endpoint: |filter| on(filter, length),
        },
        ApiRoute {
            method: Method::POST,
            path: "/Other",
            endpoint: |filter| on(filter, length),
        },
    ];

    #[tokio::test]
    async fn routes_get_their_body_limits() {
        let router: Router = router_from(LIMITED.iter())
            .layer(DefaultBodyLimit::max(DEFAULT_BODY_LIMIT))
            .with_state(());
        for (path, length, expected) in [
            (
                "/Users/AuthenticateByName",
                ANONYMOUS_BODY_LIMIT,
                StatusCode::OK,
            ),
            (
                "/Users/AuthenticateByName",
                ANONYMOUS_BODY_LIMIT + 1,
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
            ("/Other", DEFAULT_BODY_LIMIT, StatusCode::OK),
            (
                "/Other",
                DEFAULT_BODY_LIMIT + 1,
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
            ("/UserImage", 2 * DEFAULT_BODY_LIMIT, StatusCode::OK),
        ] {
            let request = Request::post(path)
                .body(Body::from(vec![b'0'; length]))
                .unwrap();
            let response = router.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), expected, "{path} with {length} bytes");
        }
    }

    #[tokio::test]
    async fn methods_on_one_path_are_merged() {
        let router: Router = router_from(SAMPLE.iter()).with_state(());
        for (method, expected) in [(Method::GET, "one"), (Method::POST, "two")] {
            let request = Request::builder()
                .method(method)
                .uri("/Sample/7")
                .body(Body::empty())
                .unwrap();
            let response = router.clone().oneshot(request).await.unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(bytes, expected);
        }
        let delete = Request::delete("/Sample/7").body(Body::empty()).unwrap();
        let response = router.oneshot(delete).await.unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
}
