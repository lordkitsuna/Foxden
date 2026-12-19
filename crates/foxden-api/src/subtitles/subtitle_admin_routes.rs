//! `SubtitleController`'s routes besides the streams: fallback fonts
//! (`EncodingOptions.FallbackFontPath`) and the remote subtitle routes,
//! which answer as Jellyfin does with no subtitle provider installed.

use std::path::Path;
use std::path::PathBuf;

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::mime_types;
use foxden_model::JfDateTime;
use foxden_model::generated::objects::FontFile;
use foxden_model::generated::objects::RemoteSubtitleInfo;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::SubtitleManagement;
use crate::http::file_response;
use crate::items::item_list;
use crate::users::user_checks;

pub const SUBTITLE_ADMIN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/FallbackFont/Fonts",
        endpoint: |filter| routing::on(filter, fallback_fonts),
    },
    ApiRoute {
        method: Method::GET,
        path: "/FallbackFont/Fonts/{name}",
        endpoint: |filter| routing::on(filter, fallback_font),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/RemoteSearch/Subtitles/{language}",
        endpoint: |filter| routing::on(filter, search_remote),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}/RemoteSearch/Subtitles/{subtitleId}",
        endpoint: |filter| routing::on(filter, download_remote),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Providers/Subtitles/Subtitles/{subtitleId}",
        endpoint: |filter| routing::on(filter, remote_subtitle),
    },
];

/// The font files sent at most, in total bytes (20 MiB).
const FONT_BYTES_LIMIT: u64 = 20_971_520;
/// The extensions the font list takes.
const FONT_EXTENSIONS: [&str; 4] = ["woff", "woff2", "ttf", "otf"];

/// A file in the fallback font folder.
struct FontEntry {
    path: PathBuf,
    name: String,
    size: u64,
    created: DateTime<Utc>,
    modified: DateTime<Utc>,
}

/// The configured fallback font folder, if any.
fn font_folder(state: &AppState) -> Result<Option<PathBuf>, ApiError> {
    let options = state
        .config
        .encoding()
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(options
        .fallback_font_path
        .filter(|path| !path.is_empty())
        .map(PathBuf::from))
}

/// The files of `folder` (not its subfolders).
async fn font_entries(folder: &Path) -> Vec<FontEntry> {
    let mut entries = Vec::new();
    let Ok(mut listing) = tokio::fs::read_dir(folder).await else {
        return entries;
    };
    while let Ok(Some(entry)) = listing.next_entry().await {
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let modified: DateTime<Utc> = metadata
            .modified()
            .map_or_else(|_| Utc::now(), DateTime::from);
        let created: DateTime<Utc> = metadata.created().map_or(modified, DateTime::from);
        entries.push(FontEntry {
            path: entry.path(),
            name: entry.file_name().to_string_lossy().into_owned(),
            size: metadata.len(),
            created,
            modified,
        });
    }
    entries
}

/// `GET /FallbackFont/Fonts` (`GetFallbackFontList`): the folder's fonts,
/// smallest first, until 20 MiB in total.
async fn fallback_fonts(
    _authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mut fonts = Vec::new();
    if let Some(folder) = font_folder(&state)? {
        let mut entries: Vec<FontEntry> = font_entries(&folder)
            .await
            .into_iter()
            .filter(|entry| {
                Path::new(&entry.name)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        FONT_EXTENSIONS
                            .iter()
                            .any(|known| known.eq_ignore_ascii_case(extension))
                    })
            })
            .collect();
        entries.sort_by(|left, right| {
            left.size
                .cmp(&right.size)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| right.modified.cmp(&left.modified))
                .then_with(|| right.created.cmp(&left.created))
        });
        let mut total = 0;
        for entry in entries {
            total += entry.size;
            if total >= FONT_BYTES_LIMIT {
                tracing::warn!("some fonts will not be sent due to size limitations");
                break;
            }
            fonts.push(FontFile {
                date_created: JfDateTime::from(entry.created),
                date_modified: JfDateTime::from(entry.modified),
                name: Some(entry.name),
                size: i64::try_from(entry.size).unwrap_or(i64::MAX),
            });
        }
    }
    negotiation.json(&fonts)
}

/// `GET /FallbackFont/Fonts/{name}` (`GetFallbackFont`): the font file;
/// an empty 200 without a folder or for an empty file (a 204 would break
/// the web client's SubtitlesOctopus).
async fn fallback_font(
    _authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    RoutePath(name): RoutePath<String>,
) -> Result<Response, ApiError> {
    let Some(folder) = font_folder(&state)? else {
        return Ok(StatusCode::OK.into_response());
    };
    let entries = font_entries(&folder).await;
    // Jellyfin's `First` fails for a name not in the folder.
    let font = entries
        .iter()
        .find(|entry| foxden_core::ordinal_ignore_case::eq(&entry.name, &name))
        .ok_or_else(|| ApiError::Internal(format!("no fallback font {name}")))?;
    if font.size == 0 {
        return Ok(StatusCode::OK.into_response());
    }
    let path = font.path.to_string_lossy();
    let content_type = mime_types::mime_type_or_octet_stream(&path);
    file_response::physical_file(&method, &headers, &font.path, &content_type, None).await
}

/// The item if the user sees it and it is a video (`GetItemById<Video>`).
async fn visible_video(
    state: &AppState,
    authorized: &Authorized<SubtitleManagement>,
    raw_id: &str,
) -> Result<Option<foxden_core::Item>, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw_id)?);
    let principal = &authorized.auth.info;
    let user = match principal.user_id {
        Some(user_id) => user_checks::find_user(state, user_id).await?,
        None => None,
    };
    let item = match &user {
        Some(user) => item_list::visible_item(state, user, id).await?,
        None => item_list::item(state, id).await?,
    };
    Ok(item.filter(|item| item.kind.is_video()))
}

/// `GET /Items/{itemId}/RemoteSearch/Subtitles/{language}`
/// (`SearchRemoteSubtitles`): no provider finds anything.
async fn search_remote(
    authorized: Authorized<SubtitleManagement>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    RoutePath((raw_id, _language)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    if visible_video(&state, &authorized, &raw_id).await?.is_none() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let none: Vec<RemoteSubtitleInfo> = Vec::new();
    negotiation.json(&none)
}

/// `POST /Items/{itemId}/RemoteSearch/Subtitles/{subtitleId}`
/// (`DownloadRemoteSubtitles`): the provider lookup fails, which Jellyfin
/// logs before answering 204.
async fn download_remote(
    authorized: Authorized<SubtitleManagement>,
    State(state): State<AppState>,
    RoutePath((raw_id, subtitle_id)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    if visible_video(&state, &authorized, &raw_id).await?.is_none() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    tracing::warn!(subtitle_id, "no subtitle provider is installed");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /Providers/Subtitles/Subtitles/{subtitleId}` (`GetRemoteSubtitles`):
/// no provider has the id (Jellyfin's `First` fails, 500).
async fn remote_subtitle(
    _authorized: Authorized<SubtitleManagement>,
    RoutePath(subtitle_id): RoutePath<String>,
) -> ApiError {
    ApiError::Internal(format!("no subtitle provider has {subtitle_id}"))
}
