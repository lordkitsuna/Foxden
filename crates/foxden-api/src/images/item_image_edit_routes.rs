//! `ImageController`'s item image edits: uploads and deletes (ADR 0018:
//! media folders are never written).
//!
//! Uploads are stored as `<data>/metadata/library/<2 hex>/<id>/<kind>.<ext>`
//! (backdrops numbered) with source `Uploaded`; a singular kind replaces
//! the item's image of that kind, a backdrop is appended. Deleting an
//! uploaded image deletes its file.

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
use foxden_core::HiddenImage;
use foxden_core::ImageSource;
use foxden_core::Item;
use foxden_core::ItemId;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::events::server_events;
use crate::images::image_routes;
use crate::images::image_upload;
use crate::items::item_list;
use crate::users::user_checks;

/// The item image edit routes.
pub const ITEM_IMAGE_EDIT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, set_image),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, set_image_by_index),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Items/{itemId}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, delete_image),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}/Images/{imageType}/{imageIndex}/Index",
        endpoint: |filter| routing::on(filter, update_index),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Items/{itemId}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, delete_image_by_index),
    },
];

/// `POST /Items/{itemId}/Images/{imageType}` (`SetItemImage`).
async fn set_image(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    RoutePath((raw_id, raw_kind)): RoutePath<(String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    upload(
        &state,
        &authorized,
        &negotiation,
        &headers,
        (&raw_id, &raw_kind),
        &body,
    )
    .await
}

/// `POST /Items/{itemId}/Images/{imageType}/{imageIndex}` (the index is
/// not used, as in Jellyfin).
async fn set_image_by_index(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    RoutePath((raw_id, raw_kind, raw_index)): RoutePath<(String, String, String)>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let _: i32 = image_routes::route_number("imageIndex", &raw_index)?;
    upload(
        &state,
        &authorized,
        &negotiation,
        &headers,
        (&raw_id, &raw_kind),
        &body,
    )
    .await
}

/// The item a request names, if the caller may see it.
async fn target_item(
    state: &AppState,
    authorized: &Authorized<RequiresElevation>,
    raw_id: &str,
) -> Result<Option<Item>, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw_id)?);
    let user_id = authorized
        .auth
        .principal()
        .and_then(|principal| principal.user_id);
    let user = match user_id {
        Some(user_id) => user_checks::find_user(state, user_id).await?,
        None => None,
    };
    match user {
        Some(user) => item_list::visible_item(state, &user, id).await,
        None => item_list::item(state, id).await,
    }
}

async fn upload(
    state: &AppState,
    authorized: &Authorized<RequiresElevation>,
    negotiation: &Negotiation,
    headers: &HeaderMap,
    (raw_id, raw_kind): (&str, &str),
    body: &[u8],
) -> Result<Response, ApiError> {
    let kind = image_routes::route_kind(raw_kind)?;
    let Some(mut item) = target_item(state, authorized, raw_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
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
    if image_upload::raster_extension(&bytes).is_none() {
        // The declared type is not what the bytes are (an SVG, say).
        return user_checks::status_text(negotiation, StatusCode::BAD_REQUEST, text);
    }
    image_upload::attach_image(state, &mut item, kind, bytes).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Items/{itemId}/Images/{imageType}?imageIndex=`.
async fn delete_image(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    RoutePath((raw_id, raw_kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let index: Option<i32> = params.optional("imageIndex")?;
    remove(
        &state,
        &authorized,
        (&raw_id, &raw_kind),
        index.unwrap_or(0),
    )
    .await
}

/// `DELETE /Items/{itemId}/Images/{imageType}/{imageIndex}`.
async fn delete_image_by_index(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    RoutePath((raw_id, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let index: i32 = image_routes::route_number("imageIndex", &raw_index)?;
    remove(&state, &authorized, (&raw_id, &raw_kind), index).await
}

/// `POST .../{imageIndex}/Index?newIndex=` (`UpdateItemImageIndex`):
/// swaps two images of a list kind in the stored order (files are never
/// renamed; a scan restores the folder's own order, ADR 0018).
async fn update_index(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    RoutePath((raw_id, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let kind = image_routes::route_kind(&raw_kind)?;
    let index: i32 = image_routes::route_number("imageIndex", &raw_index)?;
    let raw_new = params.required("newIndex")?;
    let new_index: i32 = image_routes::route_number("newIndex", raw_new)?;
    let Some(mut item) = target_item(&state, &authorized, &raw_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    if !kind.allows_multiple() {
        // `ArgumentException`: "only applicable to backdrops and screen shots".
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let positions: Vec<usize> = item
        .images
        .iter()
        .enumerate()
        .filter(|(_, image)| image.kind == kind)
        .map(|(position, _)| position)
        .collect();
    let at = |index: i32| {
        usize::try_from(index)
            .ok()
            .and_then(|index| positions.get(index).copied())
    };
    if let (Some(first), Some(second)) = (at(index), at(new_index)) {
        item.images.swap(first, second);
        state.database.items().save_images(&item).await?;
        server_events::item_updated(&state, &item);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DeleteImageAsync`: nothing when there is no such image.
async fn remove(
    state: &AppState,
    authorized: &Authorized<RequiresElevation>,
    (raw_id, raw_kind): (&str, &str),
    index: i32,
) -> Result<Response, ApiError> {
    let kind = image_routes::route_kind(raw_kind)?;
    let Some(mut item) = target_item(state, authorized, raw_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let position = usize::try_from(index).ok().and_then(|index| {
        item.images
            .iter()
            .enumerate()
            .filter(|(_, image)| image.kind == kind)
            .nth(index)
            .map(|(position, _)| position)
    });
    let Some(position) = position else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let image = item.images.remove(position);
    if image.source == ImageSource::Uploaded {
        let data_dir = &state.environment.paths.data_dir;
        image_upload::delete_uploaded_file(data_dir, item.id, &image.path).await;
    } else {
        // Library artwork: the file stays, scans leave it out.
        item.hidden_images.push(HiddenImage {
            kind: image.kind,
            path: image.path,
        });
    }
    state.database.items().save_images(&item).await?;
    server_events::item_updated(state, &item);
    Ok(StatusCode::NO_CONTENT.into_response())
}
