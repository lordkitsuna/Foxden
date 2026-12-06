//! `ImageController`'s user images: one profile image per user, uploaded
//! as base64 and stored as `<config>/users/<name>/profile.<ext>`.

use std::path::PathBuf;

use axum::body::Bytes;
use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::on;
use base64::Engine;
use chrono::SubsecRound;
use chrono::Utc;
use jf_db::UserDetails;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::image_request::ImageRequest;
use crate::image_routes;
use crate::image_routes::ImageCallRef;
use crate::image_routes::LocalCopy;
use crate::user_checks;

/// The user image routes.
pub const USER_IMAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/UserImage",
        endpoint: |filter| on(filter, get_user_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/UserImage",
        endpoint: |filter| on(filter, get_user_image),
    },
    ApiRoute {
        method: Method::POST,
        path: "/UserImage",
        endpoint: |filter| on(filter, post_user_image),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/UserImage",
        endpoint: |filter| on(filter, delete_user_image),
    },
];

/// The obsolete `/Users/{userId}/Images/...` forms (type and index are
/// ignored), left out of the spec and still served.
pub const HIDDEN_USER_IMAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| on(filter, get_legacy),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| on(filter, get_legacy),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| on(filter, get_legacy_by_index),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| on(filter, get_legacy_by_index),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| on(filter, post_legacy),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| on(filter, post_legacy_by_index),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| on(filter, delete_legacy),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| on(filter, delete_legacy_by_index),
    },
];

/// `GET`/`HEAD /UserImage?userId=` (`GetUserImage`).
async fn get_user_image(
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested = query_user(&params)?;
    serve(&state, &auth, &negotiation, &headers, &params, requested).await
}

async fn get_legacy(
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((raw_id, _kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("userId", &raw_id)?;
    serve(&state, &auth, &negotiation, &headers, &params, Some(id)).await
}

async fn get_legacy_by_index(
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((raw_id, _kind, _index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("userId", &raw_id)?;
    serve(&state, &auth, &negotiation, &headers, &params, Some(id)).await
}

fn query_user(params: &QueryParams) -> Result<Option<Uuid>, ApiError> {
    Ok(params
        .optional::<jf_model::JfGuid>("userId")?
        .map(jf_model::JfGuid::into_uuid)
        .filter(|id| !id.is_nil()))
}

/// The requested user's image, or the caller's; only `tag` and `format`
/// count, at quality 90.
async fn serve(
    state: &AppState,
    auth: &RequestAuth,
    negotiation: &Negotiation,
    headers: &HeaderMap,
    params: &QueryParams,
    requested: Option<Uuid>,
) -> Result<Response, ApiError> {
    let caller = auth.principal().and_then(|principal| principal.user_id);
    let Some(user_id) = requested.or(caller) else {
        let text = "UserId is required if unauthenticated";
        return user_checks::status_text(negotiation, StatusCode::BAD_REQUEST, text);
    };
    let user = user_checks::find_user(state, user_id).await?;
    let Some((user, path)) =
        user.and_then(|user| user.profile_image_path.clone().map(|path| (user, path)))
    else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let request = ImageRequest {
        tag: params.get("tag").map(str::to_owned),
        format: params.optional_enum("format"),
        quality: Some(90),
        ..ImageRequest::default()
    };
    let call = ImageCallRef {
        headers,
        params,
        request: &request,
    };
    let copy = LocalCopy {
        path: PathBuf::from(path),
        size: None,
    };
    image_routes::send_image(state, &call, copy, user.profile_image_modified).await
}

/// `POST /UserImage?userId=` (`PostUserImage`).
async fn post_user_image(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    body: Bytes,
) -> Result<Response, ApiError> {
    let requested = query_user(&params)?;
    upload(
        &state,
        &authorized,
        &negotiation,
        &headers,
        requested,
        &body,
    )
    .await
}

async fn post_legacy(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    RoutePath((raw_id, _kind)): RoutePath<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("userId", &raw_id)?;
    upload(&state, &authorized, &negotiation, &headers, Some(id), &body).await
}

async fn post_legacy_by_index(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    RoutePath((raw_id, _kind, _index)): RoutePath<(String, String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("userId", &raw_id)?;
    upload(&state, &authorized, &negotiation, &headers, Some(id), &body).await
}

/// The user an image request changes, if the caller may change it; else
/// the response to send (404, or 403 with `text`).
async fn target_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    negotiation: &Negotiation,
    requested: Option<Uuid>,
    text: &str,
) -> Result<Result<UserDetails, Response>, ApiError> {
    let principal = authorized
        .auth
        .principal()
        .expect("the default policy needs an authenticated caller");
    let id = user_checks::request_user_id(principal, requested)?;
    let Some(user) = user_checks::find_user(state, id).await? else {
        return Ok(Err(ApiError::Status(StatusCode::NOT_FOUND).into_response()));
    };
    if !user_checks::can_update_user(principal, &user) {
        let forbidden = user_checks::status_text(negotiation, StatusCode::FORBIDDEN, text)?;
        return Ok(Err(forbidden));
    }
    Ok(Ok(user))
}

/// Stores the base64 image in the body as the user's profile image.
async fn upload(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    negotiation: &Negotiation,
    headers: &HeaderMap,
    requested: Option<Uuid>,
    body: &[u8],
) -> Result<Response, ApiError> {
    let text = "User is not allowed to update the image.";
    let user = match target_user(state, authorized, negotiation, requested, text).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let Some(extension) = image_extension(content_type) else {
        let text = "Incorrect ContentType.";
        return user_checks::status_text(negotiation, StatusCode::BAD_REQUEST, text);
    };
    let bytes = decode_base64(body)?;
    let folder = state
        .environment
        .paths
        .config_dir
        .join("users")
        .join(&user.username);
    let path = folder.join(format!("profile{extension}"));
    write_image(&folder, &path, bytes).await?;
    if let Some(old) = user
        .profile_image_path
        .as_deref()
        .filter(|old| *old != path.to_string_lossy())
    {
        let _ = tokio::fs::remove_file(old).await;
    }
    let modified = Utc::now().trunc_subsecs(6);
    let path_text = path.to_string_lossy();
    state
        .database
        .users()
        .set_profile_image(user.id, Some((&path_text, modified)))
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `FromBase64Transform`: base64 with white space ignored.
fn decode_base64(body: &[u8]) -> Result<Vec<u8>, ApiError> {
    let text: Vec<u8> = body
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))
}

async fn write_image(
    folder: &std::path::Path,
    path: &std::path::Path,
    bytes: Vec<u8>,
) -> Result<(), ApiError> {
    let failed = |error: std::io::Error| ApiError::Internal(error.to_string());
    tokio::fs::create_dir_all(folder).await.map_err(failed)?;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    tokio::fs::write(&temporary, bytes).await.map_err(failed)?;
    tokio::fs::rename(&temporary, path).await.map_err(failed)
}

/// `TryGetImageExtensionFromContentType`: an image media type's
/// extension (`image/png; charset=utf-8` counts as `image/png`).
fn image_extension(content_type: &str) -> Option<&'static str> {
    let media_type = content_type.split(';').next()?.trim().to_ascii_lowercase();
    match media_type.as_str() {
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some(".jpg"),
        "image/png" => Some(".png"),
        "image/gif" => Some(".gif"),
        "image/webp" => Some(".webp"),
        "image/bmp" | "image/x-ms-bmp" => Some(".bmp"),
        "image/svg+xml" => Some(".svg"),
        "image/tiff" => Some(".tiff"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some(".ico"),
        "image/avif" => Some(".avif"),
        "image/jxl" => Some(".jxl"),
        _ => None,
    }
}

/// `DELETE /UserImage?userId=` (`DeleteUserImage`).
async fn delete_user_image(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested = query_user(&params)?;
    remove(&state, &authorized, &negotiation, requested).await
}

async fn delete_legacy(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    RoutePath((raw_id, _kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("userId", &raw_id)?;
    remove(&state, &authorized, &negotiation, Some(id)).await
}

async fn delete_legacy_by_index(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    RoutePath((raw_id, _kind, _index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("userId", &raw_id)?;
    remove(&state, &authorized, &negotiation, Some(id)).await
}

/// Deletes the profile image file and forgets it.
async fn remove(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    negotiation: &Negotiation,
    requested: Option<Uuid>,
) -> Result<Response, ApiError> {
    let text = "User is not allowed to delete the image.";
    let user = match target_user(state, authorized, negotiation, requested, text).await? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    if let Some(path) = &user.profile_image_path {
        if let Err(error) = tokio::fs::remove_file(path).await {
            tracing::warn!(file = %path, %error, "cannot delete a profile image");
        }
        state
            .database
            .users()
            .set_profile_image(user.id, None)
            .await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::decode_base64;
    use super::image_extension;

    #[test]
    fn content_types_and_base64() {
        assert_eq!(image_extension("image/png; charset=utf-8"), Some(".png"));
        assert_eq!(image_extension("IMAGE/JPEG"), Some(".jpg"));
        assert_eq!(image_extension("application/octet-stream"), None);
        assert_eq!(decode_base64(b"aGVs\r\nbG8=").expect("decodes"), b"hello");
        assert!(decode_base64(b"***").is_err());
    }
}
