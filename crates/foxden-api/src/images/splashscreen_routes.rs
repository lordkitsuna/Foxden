//! `ImageController`'s splashscreen: an administrator's upload
//! (`<data>/splashscreen-upload.<ext>`, recorded in the branding
//! options), else `<data>/splashscreen.png` (Jellyfin draws one from
//! library posters; we do not yet).

use std::path::Path;
use std::path::PathBuf;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::DateTime;
use chrono::Utc;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::images::image_request::ImageRequest;
use crate::images::image_routes;
use crate::images::image_routes::ImageCallRef;
use crate::images::image_routes::LocalCopy;
use crate::images::image_upload;
use crate::users::user_checks;

/// The splashscreen routes.
pub const SPLASHSCREEN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Branding/Splashscreen",
        endpoint: |filter| routing::on(filter, get_splashscreen),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Branding/Splashscreen",
        endpoint: |filter| routing::on(filter, upload_splashscreen),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Branding/Splashscreen",
        endpoint: |filter| routing::on(filter, delete_splashscreen),
    },
];

/// `GET /Branding/Splashscreen` (`GetSplashscreen`): only when enabled,
/// or for administrators; `tag` and `format` count, at quality 90.
async fn get_splashscreen(
    State(state): State<AppState>,
    auth: RequestAuth,
    headers: HeaderMap,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let branding = state.config.branding();
    let is_admin = auth.principal().is_some_and(user_checks::is_admin);
    if !branding.splashscreen_enabled && !is_admin {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let uploaded = branding
        .splashscreen_location
        .as_deref()
        .filter(|location| !location.trim().is_empty() && Path::new(location).is_file())
        .map(PathBuf::from);
    let path = match uploaded {
        Some(path) => path,
        None => {
            let drawn = state.environment.paths.data_dir.join("splashscreen.png");
            if !drawn.is_file() {
                return Err(ApiError::Status(StatusCode::NOT_FOUND));
            }
            drawn
        }
    };
    let request = ImageRequest {
        tag: params.get("tag").map(str::to_owned),
        format: params.optional_enum("format"),
        quality: Some(90),
        ..ImageRequest::default()
    };
    let call = ImageCallRef {
        headers: &headers,
        params: &params,
        request: &request,
        dlna_headers: false,
    };
    // Jellyfin gives the file no date (so a tagged request always got
    // 304); its write time is used instead (ADR 0012).
    let modified = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .map(DateTime::<Utc>::from);
    let copy = LocalCopy { path, size: None };
    image_routes::send_image(&state, &call, copy, modified).await
}

/// `POST /Branding/Splashscreen` (`UploadCustomSplashscreen`).
async fn upload_splashscreen(
    _authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let Some(extension) = image_upload::image_extension(content_type) else {
        let text = "Incorrect ContentType.";
        return user_checks::status_text(&negotiation, StatusCode::BAD_REQUEST, text);
    };
    let bytes = image_upload::decode_base64(&body)?;
    let folder = state.environment.paths.data_dir.clone();
    let path = folder.join(format!("splashscreen-upload{extension}"));
    image_upload::write_image(&folder, &path, bytes).await?;
    let mut branding = (*state.config.branding()).clone();
    branding.splashscreen_location = Some(path.to_string_lossy().into_owned());
    state
        .config
        .save_branding(branding)
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Branding/Splashscreen` (`DeleteCustomSplashscreen`): the
/// upload's file goes and the setting is cleared.
async fn delete_splashscreen(
    _authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let mut branding = (*state.config.branding()).clone();
    let uploaded = branding
        .splashscreen_location
        .clone()
        .filter(|location| !location.trim().is_empty() && Path::new(location).is_file());
    if let Some(location) = uploaded {
        if let Err(error) = tokio::fs::remove_file(&location).await {
            tracing::warn!(file = %location, %error, "cannot delete the splashscreen");
        }
        branding.splashscreen_location = None;
        state
            .config
            .save_branding(branding)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
