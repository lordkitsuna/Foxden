//! The routes of `HlsSegmentController`: legacy HLS paths that serve
//! files from the transcode folder (the segments of `live.m3u8`), and
//! stopping a session's encodings. They require a token (ADR 0020;
//! Jellyfin leaves the segment routes anonymous).

use std::any::Any;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::RawPathParams;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::mime_types;
use foxden_media::transcode_manager::JobFiles;
use foxden_media::transcoding_job::TranscodingJobKind;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::Playback;
use crate::QueryParams;
use crate::hls::hls_transcode::SegmentServed;
use crate::http::api_route;
use crate::http::file_response;
use crate::http::file_response::ServedFile;
use crate::http::file_response::ServedTypes;
use crate::users::user_checks;

/// The routes.
pub const HLS_SEGMENT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/hls/{segmentId}/stream.mp3",
        endpoint: |filter| routing::on(filter, legacy_audio_segment),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/hls/{segmentId}/stream.aac",
        endpoint: |filter| routing::on(filter, legacy_audio_segment),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/hls/{playlistId}/stream.m3u8",
        endpoint: |filter| routing::on(filter, legacy_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/hls/{playlistId}/{segmentId}.{segmentContainer}",
        endpoint: |filter| routing::on(filter, legacy_video_segment),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Videos/ActiveEncodings",
        endpoint: |filter| routing::on(filter, stop_encoding),
    },
];

/// `GetHlsAudioSegmentLegacy`: `<transcode folder>/<segmentId>.mp3`
/// (or `.aac`), sent as it is.
async fn legacy_audio_segment(
    _authorized: Authorized<Playback>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    route: RawPathParams,
    request: Parts,
) -> Result<Response, ApiError> {
    let segment_id = route_value(&route, "segmentId");
    let extension = path_extension(request.uri.path());
    let folder = state.transcode_folder();
    let Some(file) = inside(&folder, &format!("{segment_id}{extension}")) else {
        return invalid_segment(&negotiation);
    };
    let content_type = file_response::served_type(
        mime_types::mime_type_or_octet_stream(&file.to_string_lossy()),
        ServedTypes::Media,
    );
    let served = ServedFile {
        path: &file,
        content_type: &content_type,
        download_name: None,
    };
    file_response::ffmpeg_output(&request.method, &request.headers, served).await
}

/// `GetHlsPlaylistLegacy`: the file it would send always ends in
/// `.m3u8`, which the action refuses, so every request is a 400.
async fn legacy_playlist(
    _authorized: Authorized<Playback>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    invalid_segment(&negotiation)
}

/// `GetHlsVideoSegmentLegacy`: `<transcode folder>/<segmentId>.<ext>` of
/// a playback whose files contain `playlistId` (the segments of
/// `live.m3u8`), counted as a request of its job while it is sent.
/// Jellyfin takes the first matching file in directory order, which may
/// be a segment and then counts nothing; the playlist is preferred here.
async fn legacy_video_segment(
    _authorized: Authorized<Playback>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    route: RawPathParams,
    request: Parts,
) -> Result<Response, ApiError> {
    let playlist_id = route_value(&route, "playlistId").to_lowercase();
    let dotted = route_value(&route, "segmentId.segmentContainer");
    let Some(parts) = api_route::dotted_parameter(&dotted) else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let extension = format!(".{}", parts.second);
    let folder = state.transcode_folder();
    let Some(file) = inside(&folder, &format!("{}{extension}", parts.first)) else {
        return invalid_segment(&negotiation);
    };
    let Some(playlist) = playback_file(&folder, &playlist_id, &extension).await else {
        return user_checks::status_text(
            &negotiation,
            StatusCode::NOT_FOUND,
            "Hls segment not found.",
        );
    };
    let manager = Arc::clone(&state.media.transcodes);
    let keep: Box<dyn Any + Send + Sync> =
        match manager.begin_request(&playlist, TranscodingJobKind::Hls) {
            Some(job) => Box::new(SegmentServed::without_position(Arc::clone(&manager), job)),
            None => Box::new(()),
        };
    let content_type = file_response::served_type(
        mime_types::mime_type_or_octet_stream(&file.to_string_lossy()),
        ServedTypes::Media,
    );
    let served = ServedFile {
        path: &file,
        content_type: &content_type,
        download_name: None,
    };
    file_response::ffmpeg_output_keeping(&request.method, &request.headers, served, keep).await
}

/// A file of the transcode folder whose name contains `playlist_id`
/// (ignoring case) and ends in `extension` or `.m3u8`, the playlist
/// first. Jellyfin matches the whole path, so a `playlistId` that is
/// part of the folder's own path matched every file; the name alone is
/// matched here.
async fn playback_file(folder: &Path, playlist_id: &str, extension: &str) -> Option<PathBuf> {
    let mut entries = tokio::fs::read_dir(folder).await.ok()?;
    let extension = extension.to_lowercase();
    let mut segment = None;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if !name.contains(playlist_id) {
            continue;
        }
        if name.ends_with(".m3u8") {
            return Some(entry.path());
        }
        if segment.is_none() && name.ends_with(&extension) {
            segment = Some(entry.path());
        }
    }
    segment
}

/// `folder/name` when it stays inside `folder` (`Path.GetFullPath` and
/// the folder check).
fn inside(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut path = folder.to_path_buf();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (path.parent() == Some(folder)).then_some(path)
}

/// The request path's extension with its dot (`.mp3`).
fn path_extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default()
}

fn route_value(route: &RawPathParams, name: &str) -> String {
    route
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
        .unwrap_or_default()
}

fn invalid_segment(negotiation: &Negotiation) -> Result<Response, ApiError> {
    user_checks::status_text(negotiation, StatusCode::BAD_REQUEST, "Invalid segment.")
}

/// `StopEncodingProcess`: closes the play session's (or the device's)
/// open remuxes and kills its ffmpeg jobs, deleting their files. Only
/// administrators may name another device than the caller's (403;
/// stricter than Jellyfin).
async fn stop_encoding(
    authorized: Authorized<DefaultPolicy>,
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
    let principal = &authorized.auth.info;
    let own_device = principal
        .device_id
        .as_deref()
        .zip(device_id)
        .is_some_and(|(own, named)| own.eq_ignore_ascii_case(named));
    if !own_device && !user_checks::is_admin(principal) {
        return Err(ApiError::Exception(StatusCode::FORBIDDEN));
    }
    state.media.hls_jobs.stop(device_id, play_session_id);
    state
        .media
        .transcodes
        .kill_jobs(
            device_id.unwrap_or_default(),
            play_session_id,
            JobFiles::DeleteLater,
        )
        .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}
