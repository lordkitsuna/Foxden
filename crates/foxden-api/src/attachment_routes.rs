//! `VideoAttachmentsController`: a media source's attached file (fonts
//! above all, for clients that draw ASS subtitles themselves), as
//! `AttachmentExtractor.GetAttachment` serves it.
//!
//! Anonymous, as in Jellyfin; with a token, the item must be one its user
//! may see. The file comes from the source's attachment folder, where
//! burn-in extracts them too (`burn_in_files`); a missing one is extracted
//! natively first (Matroska only; images are never extracted, where
//! Jellyfin refuses only `mjpeg`), one extraction per folder at a time.

use std::path::PathBuf;

use axum::body::Body;
use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_core::MediaAttachment;
use foxden_media::MediaSource;
use foxden_media::attachment_extraction;
use foxden_model::JfGuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::RequestAuth;
use crate::burn_in_files;
use crate::image_routes;
use crate::item_list;
use crate::media_batch::MediaBatch;
use crate::static_stream;
use crate::static_stream::SourceChoice;
use crate::user_checks;

pub const ATTACHMENT_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Videos/{videoId}/{mediaSourceId}/Attachments/{index}",
    endpoint: |filter| routing::on(filter, attachment),
}];

/// `GET /Videos/{videoId}/{mediaSourceId}/Attachments/{index}`
/// (`GetAttachment`).
async fn attachment(
    State(state): State<AppState>,
    auth: RequestAuth,
    RoutePath((video_id, media_source_id, index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let video_id = user_checks::route_guid("videoId", &video_id)?;
    let index = image_routes::route_number::<i32>("index", &index)?;
    let item = item_list::visible_to_request(&state, &auth, ItemId::from_uuid(video_id))
        .await?
        .ok_or_else(not_found)?;
    let choice = SourceChoice {
        media_source_id: Some(&media_source_id),
        live_stream_id: None,
    };
    let source = static_stream::source_of(&state, &item, choice).await?;
    // A version's source belongs to that version's item.
    let owner = match source.id.parse::<JfGuid>() {
        Ok(id) if ItemId::from_uuid(id.into_uuid()) != item.id => {
            item_list::visible_to_request(&state, &auth, ItemId::from_uuid(id.into_uuid()))
                .await?
                .ok_or_else(not_found)?
        }
        _ => item,
    };
    let batch = MediaBatch::load(&state, std::slice::from_ref(&owner), None).await?;
    let attachment = batch
        .attachments(&owner)
        .iter()
        .find(|attachment| attachment.index == index)
        .filter(|attachment| {
            !attachment
                .codec
                .as_deref()
                .is_some_and(|codec| codec.eq_ignore_ascii_case("mjpeg"))
        })
        .ok_or_else(not_found)?;
    let path = extracted_file(&state, &source, attachment).await?;
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| not_found())?;
    let content_type = attachment
        .mime_type
        .as_deref()
        .filter(|mime| !mime.trim().is_empty() && !is_active_content(mime))
        .unwrap_or("application/octet-stream");
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
    let mut response = Response::new(body);
    let value = HeaderValue::from_str(content_type)
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, value);
    // The media file names the type: never let a browser run it as a
    // page of the server's origin.
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    Ok(response)
}

/// A type a browser would render as a document or run (HTML, XML, SVG,
/// scripts): sent as plain bytes instead.
fn is_active_content(mime: &str) -> bool {
    let mime = mime.to_ascii_lowercase();
    ["html", "xml", "svg", "javascript", "ecmascript", "pdf"]
        .iter()
        .any(|kind| mime.contains(kind))
}

/// Where `attachment` of `source` is on disk (named after its file name's
/// leaf, else its index), extracted first when missing.
///
/// # Errors
/// The extraction cannot run.
async fn extracted_file(
    state: &AppState,
    source: &MediaSource,
    attachment: &MediaAttachment,
) -> Result<PathBuf, ApiError> {
    let folder = burn_in_files::attachment_folder(state, &source.id).ok_or_else(not_found)?;
    let index_name = attachment.index.to_string();
    let name = attachment
        .file_name
        .as_deref()
        .and_then(|name| name.rsplit(['/', '\\']).next())
        .filter(|leaf| !leaf.is_empty() && *leaf != "." && *leaf != "..")
        .unwrap_or(&index_name);
    let path = folder.join(name);
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(path);
    }
    let Some(media) = source.path.clone().map(PathBuf::from) else {
        return Ok(path);
    };
    // A player asks for every font at once: the first request extracts
    // them all, the others wait for it.
    let turn = state.attachment_extractions.turn(folder.clone()).await;
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(path);
    }
    let extracted = tokio::task::spawn_blocking(move || {
        attachment_extraction::extract_attachments(&media, &folder)
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?;
    drop(turn);
    if let Err(error) = extracted {
        tracing::warn!(%error, "cannot extract attachments");
    }
    Ok(path)
}

fn not_found() -> ApiError {
    ApiError::Exception(StatusCode::NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_and_scripts_are_not_served_as_such() {
        assert!(is_active_content("text/html"), "a page");
        assert!(is_active_content("Image/SVG+XML"), "svg");
        assert!(is_active_content("application/javascript"), "a script");
        assert!(!is_active_content("font/ttf"), "a font");
        assert!(!is_active_content("application/vnd.ms-opentype"), "a font");
        assert!(!is_active_content("image/jpeg"), "a cover");
    }
}
