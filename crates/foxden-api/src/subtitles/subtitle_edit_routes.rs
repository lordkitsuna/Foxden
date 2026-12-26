//! Subtitle upload and delete (`SubtitleController.UploadSubtitle`,
//! `DeleteSubtitle`). Media folders stay read-only (ADR 0023): uploads go
//! to the item's internal metadata folder, deleting an upload deletes its
//! file, deleting a sidecar in the media folder hides it from scans. The
//! item's streams are probed again at once (Jellyfin queues a refresh).

use std::path::Path;
use std::path::PathBuf;

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use base64::Engine;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::MediaStreamType;
use foxden_core::ServerPaths;
use foxden_model::generated::objects::UploadSubtitleDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::SubtitleManagement;
use crate::events::server_events;
use crate::images::image_routes;
use crate::images::image_upload;
use crate::items::item_list;
use crate::users::user_checks;

pub const SUBTITLE_EDIT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Videos/{itemId}/Subtitles",
        endpoint: |filter| routing::on(filter, upload),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Videos/{itemId}/Subtitles/{index}",
        endpoint: |filter| routing::on(filter, delete),
    },
];

/// `NamingOptions.SubtitleFileExtensions`, the formats an upload may have.
const UPLOAD_FORMATS: [&str; 9] = [
    "ass", "mks", "sami", "smi", "srt", "ssa", "sub", "sup", "vtt",
];

/// The item `raw_id` when the caller's user (if any) sees it.
async fn visible(
    state: &AppState,
    auth: &RequestAuth,
    raw_id: &str,
) -> Result<Option<Item>, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw_id)?);
    item_list::visible_to_request(state, auth, id).await
}

/// `<metadata>/library/<id[..2]>/<id>` (`GetInternalMetadataPath`).
fn metadata_folder(state: &AppState, id: ItemId) -> PathBuf {
    ServerPaths::item_metadata_dir(&state.environment.paths.metadata_dir(), id)
}

/// `POST /Videos/{itemId}/Subtitles` (`UploadSubtitle`): the base64 data
/// saved as `<video stem>.<language>[.forced][.sdh].<format>` (with
/// `.0`, `.1`... before the format when taken) in the item's metadata
/// folder, whatever `SaveSubtitlesWithMedia` says (ADR 0023).
async fn upload(
    authorized: Authorized<SubtitleManagement>,
    State(state): State<AppState>,
    RoutePath(raw_id): RoutePath<String>,
    body: Result<JsonBody<UploadSubtitleDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(upload) = body.map_err(|rejection| rejection.for_parameter("body"))?;
    let item = visible(&state, &authorized.auth, &raw_id)
        .await?
        .filter(|item| item.kind.is_video())
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    let format = upload.format.to_ascii_lowercase();
    // `ArgumentException`s: an unknown format, a language naming folders.
    let language = upload.language.to_lowercase();
    if !UPLOAD_FORMATS.contains(&format.as_str()) || language.contains(['/', '\\']) {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(upload.data.split_whitespace().collect::<String>())
        .map_err(|error| ApiError::Internal(format!("invalid base64 subtitle data: {error}")))?;
    let video = item
        .path
        .as_deref()
        .ok_or_else(|| ApiError::Internal("the video has no path".to_owned()))?;
    let stem = Path::new(video)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut name = format!("{stem}.{language}");
    if upload.is_forced {
        name.push_str(".forced");
    }
    if upload.is_hearing_impaired {
        name.push_str(".sdh");
    }
    let folder = metadata_folder(&state, item.id);
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    write_new(&folder, &name, &format, &data).await?;
    refresh(&state, item.id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Writes `data` to `<folder>/<name>.<format>`, or the first free
/// `<name>.<n>.<format>` (`TrySaveToFiles`).
async fn write_new(folder: &Path, name: &str, format: &str, data: &[u8]) -> Result<(), ApiError> {
    let mut path = folder.join(format!("{name}.{format}"));
    let mut counter = 0;
    loop {
        let created = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await;
        match created {
            Ok(mut file) => {
                use tokio::io::AsyncWriteExt;
                return file
                    .write_all(data)
                    .await
                    .map_err(|error| ApiError::Internal(error.to_string()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                path = folder.join(format!("{name}.{counter}.{format}"));
                counter += 1;
            }
            Err(error) => return Err(ApiError::Internal(error.to_string())),
        }
    }
}

/// `DELETE /Videos/{itemId}/Subtitles/{index}` (`DeleteSubtitle`): an
/// uploaded subtitle's file is deleted; a sidecar in the media folder is
/// hidden from scans instead (ADR 0023).
async fn delete(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    RoutePath((raw_id, raw_index)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let index: i32 = image_routes::route_number("index", &raw_index)?;
    let Some(mut item) = visible(&state, &authorized.auth, &raw_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let mut media = state.database.items().media_of(&[item.id]).await?;
    let streams = media
        .remove(&item.id)
        .map(|media| media.streams)
        .unwrap_or_default();
    // Jellyfin's `[0]` on no stream, and `DeleteFile(null)` for an embedded
    // one: `ArgumentException`s.
    let path = streams
        .iter()
        .find(|stream| stream.kind == MediaStreamType::Subtitle && stream.index == index)
        .and_then(|stream| stream.path.clone())
        .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?;
    let metadata = metadata_folder(&state, item.id);
    if image_upload::is_below(Path::new(&path), &metadata) {
        match tokio::fs::remove_file(&path).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(ApiError::Internal(error.to_string()));
            }
            _ => {}
        }
    } else if let Some(file) = &mut item.file {
        if !file.hidden_sidecars.contains(&path) {
            file.hidden_sidecars.push(path);
        }
        state.database.items().save(&item).await?;
        server_events::item_updated(&state, &item);
    }
    refresh(&state, item.id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The item's streams probed again and saved.
async fn refresh(state: &AppState, id: ItemId) -> Result<(), ApiError> {
    state
        .scans
        .refresh_item_media(id)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(())
}
