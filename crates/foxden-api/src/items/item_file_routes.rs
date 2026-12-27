//! The file routes of `LibraryController`: an item's original file
//! (`GetFile`) and its download (`GetDownload`).

use std::path::Path;
use std::path::PathBuf;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::mime_types;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Download;
use crate::Playback;
use crate::UserItemTarget;
use crate::events::activity_entries;
use crate::events::activity_entries::ContentDownload;
use crate::events::activity_log;
use crate::http::file_response;
use crate::http::file_response::ServedTypes;
use crate::items::item_access;
use crate::playback::media_info_routes;

/// The item file routes.
pub const ITEM_FILE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/File",
        endpoint: |filter| routing::on(filter, file),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/Download",
        endpoint: |filter| routing::on(filter, download),
    },
];

/// `GET /Items/{itemId}/File` (`GetFile`): the item's file with ranges,
/// for any item the caller can see (404 otherwise). An item without a
/// path is a 400 (Jellyfin's `ArgumentNullException`). Sent inline, so
/// only audio, video and image types other than SVG are kept; anything
/// else (a book, a `.html` file) is `application/octet-stream`.
async fn file(
    authorized: Authorized<Playback>,
    State(state): State<AppState>,
    target: UserItemTarget,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let (_, item) = media_info_routes::user_and_item(&state, info, None, target.item_id).await?;
    let path = item
        .path
        .as_deref()
        .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?;
    let content_type = file_response::served_type(
        mime_types::mime_type_or_octet_stream(path),
        ServedTypes::MediaAndImages,
    );
    file_response::physical_file(&method, &headers, Path::new(path), &content_type, None).await
}

/// `GET /Items/{itemId}/Download` (`GetDownload`): the file as an
/// attachment named after it, when the item can be downloaded (400
/// otherwise, Jellyfin's `ArgumentException`). A symbolic link is
/// followed to its target, whose name gives the content type (an
/// attachment, and inert as every physical file).
async fn download(
    authorized: Authorized<Download>,
    State(state): State<AppState>,
    target: UserItemTarget,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let (user, item) = media_info_routes::user_and_item(&state, info, None, target.item_id).await?;
    if !item_access::can_download(&item, user.as_ref()) {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    if let Some(user) = &user {
        // `LogDownloadAsync`.
        let culture = state.config.server().ui_culture.clone();
        let download = ContentDownload {
            user_id: user.id,
            user_name: &user.username,
            item_id: item.id.as_uuid(),
            item_name: &item.names.name,
            client: info.client.as_deref(),
            device: info.device.as_deref(),
        };
        let entry = activity_entries::content_download(&culture, download);
        activity_log::add_activity(&state, entry).await;
    }
    let path = item.path.as_deref().unwrap_or_default();
    let name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().replace('"', ""));
    let target_path = final_target(Path::new(path)).await;
    let content_type = mime_types::mime_type_or_octet_stream(&target_path.to_string_lossy());
    file_response::physical_file(
        &method,
        &headers,
        &target_path,
        &content_type,
        name.as_deref(),
    )
    .await
}

/// `FileSystemHelper.ResolveLinkTarget(returnFinalTarget: true)`: the
/// final target of a symbolic link when it exists, else the path.
async fn final_target(path: &Path) -> PathBuf {
    let is_link = tokio::fs::symlink_metadata(path)
        .await
        .is_ok_and(|metadata| metadata.file_type().is_symlink());
    if !is_link {
        return path.to_owned();
    }
    tokio::fs::canonicalize(path)
        .await
        .unwrap_or_else(|_| path.to_owned())
}
