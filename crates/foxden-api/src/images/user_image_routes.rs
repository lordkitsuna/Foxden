//! `ImageController`'s user images: one profile image per user, uploaded
//! as base64 and stored as `<config>/users/<name>/profile.<ext>`.

use std::io::ErrorKind;
use std::path::Path;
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
use axum::routing;
use chrono::SubsecRound;
use chrono::Utc;
use foxden_db::UserDetails;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::images::image_request::ImageRequest;
use crate::images::image_routes;
use crate::images::image_routes::ImageCallRef;
use crate::images::image_routes::LocalCopy;
use crate::images::image_upload;
use crate::users::user_checks;

/// The user image routes.
pub const USER_IMAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/UserImage",
        endpoint: |filter| routing::on(filter, get_user_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/UserImage",
        endpoint: |filter| routing::on(filter, get_user_image),
    },
    ApiRoute {
        method: Method::POST,
        path: "/UserImage",
        endpoint: |filter| routing::on(filter, post_user_image),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/UserImage",
        endpoint: |filter| routing::on(filter, delete_user_image),
    },
];

/// The obsolete `/Users/{userId}/Images/...` forms (type and index are
/// ignored), left out of the spec and still served.
pub const HIDDEN_USER_IMAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, get_legacy),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, get_legacy),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, get_legacy_by_index),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, get_legacy_by_index),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, post_legacy),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, post_legacy_by_index),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Users/{userId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, delete_legacy),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Users/{userId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, delete_legacy_by_index),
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
        .optional::<foxden_model::JfGuid>("userId")?
        .map(foxden_model::JfGuid::into_uuid)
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
    // Anyone may ask for a user's image: a path from an import or restore
    // that leads out of the users folder is not served.
    if !image_upload::is_below(Path::new(&path), &users_folder(state)) {
        tracing::info!(file = %path, "a profile image outside the users folder is not served");
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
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
        dlna_headers: true,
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
    let text = "Incorrect ContentType.";
    if image_upload::image_extension(content_type).is_none() {
        return user_checks::status_text(negotiation, StatusCode::BAD_REQUEST, text);
    }
    let bytes = image_upload::decode_base64(body)?;
    // The extension follows the bytes, which must be a raster image: an
    // SVG declared as a PNG is refused too.
    let Some(extension) = image_upload::raster_extension(&bytes) else {
        return user_checks::status_text(negotiation, StatusCode::BAD_REQUEST, text);
    };
    let folder = foxden_core::user_folder(&users_folder(state), &user.username, user.id);
    let path = folder.join(format!("profile{extension}"));
    image_upload::write_image(&folder, &path, bytes).await?;
    if let Some(old) = user
        .profile_image_path
        .as_deref()
        .filter(|old| *old != path.to_string_lossy())
    {
        delete_profile_file(state, old).await;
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
        delete_profile_file(state, path).await;
        state
            .database
            .users()
            .set_profile_image(user.id, None)
            .await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `<config>/users`, where the users' folders are.
fn users_folder(state: &AppState) -> PathBuf {
    state.environment.paths.config_dir.join("users")
}

/// Deletes the profile image file `path` names, but only below
/// `<config>/users`, where uploads and imports put them: the path comes
/// from the database, which an import or a restore filled, so one
/// elsewhere stays on disk (audit 2026-12-25).
async fn delete_profile_file(state: &AppState, path: &str) {
    if !image_upload::is_below(Path::new(path), &users_folder(state)) {
        tracing::info!(
            file = path,
            "a profile image outside the users folder is not deleted"
        );
        return;
    }
    match tokio::fs::remove_file(path).await {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            tracing::warn!(file = path, %error, "cannot delete a profile image");
        }
        _ => {}
    }
}
