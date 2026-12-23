//! `RemoteImageController`. No remote image provider is enabled (Phase
//! 19), so the lists are empty; a download by URL is served: the image is
//! fetched (through the remote image cache) and stored as the item's
//! uploaded image of that kind, under the data folder (ADR 0018).

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_model::generated::enums::ImageType;
use foxden_model::generated::objects::ImageProviderInfo;
use foxden_model::generated::objects::RemoteImageResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::images::image_upload;
use crate::items::item_list;
use crate::users::user_checks;

/// The remote image routes.
pub const REMOTE_IMAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/RemoteImages",
        endpoint: |filter| routing::on(filter, remote_images),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}/RemoteImages/Download",
        endpoint: |filter| routing::on(filter, download_remote_image),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/RemoteImages/Providers",
        endpoint: |filter| routing::on(filter, remote_image_providers),
    },
];

/// The item a request names, if the caller may see it; else a 404.
async fn requested_item(
    state: &AppState,
    auth: &RequestAuth,
    raw_id: &str,
) -> Result<Item, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw_id)?);
    item_list::visible_to_request(state, auth, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `GET /Items/{itemId}/RemoteImages` (`GetRemoteImages`): the query
/// binds (`type` as a nullable enum; bad numbers or bools are a 400),
/// then no images from no providers.
async fn remote_images(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let _: Option<ImageType> = params.optional_enum("type");
    let _: Option<i32> = params.optional("startIndex")?;
    let _: Option<i32> = params.optional("limit")?;
    let _: Option<bool> = params.optional_bool("includeAllLanguages")?;
    requested_item(&state, &authorized.auth, &raw_id).await?;
    negotiation.json(&RemoteImageResult {
        images: Some(Vec::new()),
        providers: Some(Vec::new()),
        total_record_count: 0,
    })
}

/// `GET /Items/{itemId}/RemoteImages/Providers` (`GetRemoteImageProviders`).
async fn remote_image_providers(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    requested_item(&state, &authorized.auth, &raw_id).await?;
    let providers: Vec<ImageProviderInfo> = Vec::new();
    negotiation.json(&providers)
}

/// `POST /Items/{itemId}/RemoteImages/Download?type=&imageUrl=`
/// (`DownloadRemoteImage`). `type` is required (a 400 when missing or
/// unknown); a missing URL or a failed or non-image download is a 500,
/// as Jellyfin's `HttpClient` throws. The administrator's URL may name a
/// local address (NFO image URLs may not).
async fn download_remote_image(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    params.required("type")?;
    let kind: ImageType = params
        .optional("type")?
        .ok_or_else(|| ApiError::Internal("type is required".to_owned()))?;
    let kind: foxden_core::ImageType = kind
        .as_str()
        .parse()
        .map_err(|_| ApiError::Internal(format!("unknown image type {}", kind.as_str())))?;
    let url = params.get("imageUrl").map(str::to_owned);
    let mut item = requested_item(&state, &authorized.auth, &raw_id).await?;
    let Some(url) = url.filter(|url| !url.trim().is_empty()) else {
        return Err(ApiError::Internal(
            "An invalid request URI was provided.".to_owned(),
        ));
    };
    let fetched = state
        .remote_images
        .fetch_trusted(&url)
        .await
        .map_err(|error| ApiError::Internal(format!("{url}: {error}")))?;
    let bytes = tokio::fs::read(&fetched.path)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    let extension = fetched
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        .map_or_else(|| ".jpg".to_owned(), |extension| format!(".{extension}"));
    image_upload::attach_image(&state, &mut item, kind, bytes, &extension).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
