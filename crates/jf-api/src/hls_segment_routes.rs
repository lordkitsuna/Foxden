//! The routes of `HlsSegmentController`: legacy HLS paths that serve
//! files from the transcode folder, and stopping a session's encodings.
//! Remuxes write no files, so the file routes find none until Phase 12.
//! They require a token (ADR 0020; Jellyfin leaves the segment routes
//! anonymous).

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::on;
use jf_media::transcode_manager::JobFiles;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::user_checks;

/// The routes.
pub const HLS_SEGMENT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/hls/{segmentId}/stream.mp3",
        endpoint: |filter| on(filter, legacy_audio_segment),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/hls/{segmentId}/stream.aac",
        endpoint: |filter| on(filter, legacy_audio_segment),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/hls/{playlistId}/stream.m3u8",
        endpoint: |filter| on(filter, legacy_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/hls/{playlistId}/{segmentId}.{segmentContainer}",
        endpoint: |filter| on(filter, legacy_video_segment),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Videos/ActiveEncodings",
        endpoint: |filter| on(filter, stop_encoding),
    },
];

/// `GetHlsAudioSegmentLegacy`: `<transcode folder>/<segmentId>.<ext>`,
/// never written by a remux (Jellyfin's missing file, 404).
async fn legacy_audio_segment(_authorized: Authorized<DefaultPolicy>) -> ApiError {
    ApiError::Exception(StatusCode::NOT_FOUND)
}

/// `GetHlsPlaylistLegacy`: the file it would send always ends in
/// `.m3u8`, which the action refuses, so every request is a 400.
async fn legacy_playlist(
    _authorized: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    user_checks::status_text(&negotiation, StatusCode::BAD_REQUEST, "Invalid segment.")
}

/// `GetHlsVideoSegmentLegacy`: needs a playlist file of the playback in
/// the transcode folder; remuxes write none.
async fn legacy_video_segment(
    _authorized: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    user_checks::status_text(
        &negotiation,
        StatusCode::NOT_FOUND,
        "Hls segment not found.",
    )
}

/// `StopEncodingProcess`: closes the play session's (or the device's)
/// open remuxes and kills its ffmpeg jobs, deleting their files.
async fn stop_encoding(
    _authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    for name in ["deviceId", "playSessionId"] {
        if let Err(ApiError::Validation(mut missing)) = params.required(name) {
            errors.append(&mut missing);
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::Validation(errors));
    }
    let device_id = params.get("deviceId");
    let play_session_id = params.get("playSessionId");
    state.hls_jobs.stop(device_id, play_session_id);
    state
        .transcodes
        .kill_jobs(
            device_id.unwrap_or_default(),
            play_session_id,
            JobFiles::Delete,
        )
        .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}
