//! `ImageController`'s by-name images: artists, genres, music genres,
//! people and studios, found by name as `Get<Kind>(name)` finds them (no
//! token needed, no visibility check).

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemKind;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Negotiation;
use crate::QueryParams;
use crate::images::image_request::ImageRequest;
use crate::images::image_routes;
use crate::images::image_routes::ImageCallRef;
use crate::items::by_name_routes;

/// The by-name image routes.
pub const BY_NAME_IMAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Genres/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, genre_image),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Genres/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, genre_image_by_index),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Genres/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, genre_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Genres/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, genre_image_by_index),
    },
    ApiRoute {
        method: Method::GET,
        path: "/MusicGenres/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, music_genre_image),
    },
    ApiRoute {
        method: Method::GET,
        path: "/MusicGenres/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, music_genre_image_by_index),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/MusicGenres/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, music_genre_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/MusicGenres/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, music_genre_image_by_index),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Persons/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, person_image),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Persons/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, person_image_by_index),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Persons/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, person_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Persons/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, person_image_by_index),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Studios/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, studio_image),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Studios/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, studio_image_by_index),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Studios/{name}/Images/{imageType}",
        endpoint: |filter| routing::on(filter, studio_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Studios/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, studio_image_by_index),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Artists/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, artist_image),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Artists/{name}/Images/{imageType}/{imageIndex}",
        endpoint: |filter| routing::on(filter, artist_image),
    },
];

/// Which by-name image a request names.
struct NamedImage {
    kind: ItemKind,
    name: String,
    raw_kind: String,
    raw_index: Option<String>,
}

/// `GET`/`HEAD /Genres/{name}/Images/{imageType}`.
async fn genre_image(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::Genre,
        name,
        raw_kind,
        raw_index: None,
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /Genres/{name}/Images/{imageType}/{imageIndex}`.
async fn genre_image_by_index(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::Genre,
        name,
        raw_kind,
        raw_index: Some(raw_index),
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /MusicGenres/{name}/Images/{imageType}`.
async fn music_genre_image(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::MusicGenre,
        name,
        raw_kind,
        raw_index: None,
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /MusicGenres/{name}/Images/{imageType}/{imageIndex}`.
async fn music_genre_image_by_index(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::MusicGenre,
        name,
        raw_kind,
        raw_index: Some(raw_index),
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /Persons/{name}/Images/{imageType}`.
async fn person_image(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::Person,
        name,
        raw_kind,
        raw_index: None,
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /Persons/{name}/Images/{imageType}/{imageIndex}`.
async fn person_image_by_index(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::Person,
        name,
        raw_kind,
        raw_index: Some(raw_index),
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /Studios/{name}/Images/{imageType}`.
async fn studio_image(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind)): RoutePath<(String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::Studio,
        name,
        raw_kind,
        raw_index: None,
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /Studios/{name}/Images/{imageType}/{imageIndex}`.
async fn studio_image_by_index(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::Studio,
        name,
        raw_kind,
        raw_index: Some(raw_index),
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

/// `GET`/`HEAD /Artists/{name}/Images/{imageType}/{imageIndex}`.
async fn artist_image(
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    params: QueryParams,
    RoutePath((name, raw_kind, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let call = NamedImage {
        kind: ItemKind::MusicArtist,
        name,
        raw_kind,
        raw_index: Some(raw_index),
    };
    serve(&state, &negotiation, &headers, &params, call).await
}

async fn serve(
    state: &AppState,
    negotiation: &Negotiation,
    headers: &HeaderMap,
    params: &QueryParams,
    named: NamedImage,
) -> Result<Response, ApiError> {
    let image_kind = image_routes::route_kind(&named.raw_kind)?;
    let mut request = ImageRequest::from_query(params)?;
    if let Some(raw_index) = &named.raw_index {
        request.index = Some(image_routes::route_number("imageIndex", raw_index)?);
    }
    let item = by_name_routes::find_by_name(state, named.kind, &named.name).await?;
    let call = ImageCallRef {
        headers,
        params,
        request: &request,
        dlna_headers: true,
    };
    image_routes::serve_item(state, negotiation, &call, image_kind, &item).await
}
