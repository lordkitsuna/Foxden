//! `LibraryController`'s update reports: other programs (Sonarr, Radarr,
//! download tools) say media changed, by provider id or by path.
//! Jellyfin hands the matching paths to its library monitor, which
//! refreshes them after a quiet period; here they ask for the
//! incremental scan the monitor asks for, which finds new and changed
//! files in every library. Repeated reports before the scan starts make
//! one scan.

use std::path::Path;

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemKind;
use foxden_model::generated::objects::MediaUpdateInfoDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::QueryParams;

/// The update report routes.
pub const LIBRARY_UPDATE_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::POST, "/Library/Series/Added", |filter| {
        routing::on(filter, series_updated)
    }),
    ApiRoute::new(Method::POST, "/Library/Series/Updated", |filter| {
        routing::on(filter, series_updated)
    }),
    ApiRoute::new(Method::POST, "/Library/Movies/Added", |filter| {
        routing::on(filter, movies_updated)
    }),
    ApiRoute::new(Method::POST, "/Library/Movies/Updated", |filter| {
        routing::on(filter, movies_updated)
    }),
    ApiRoute::new(Method::POST, "/Library/Media/Updated", |filter| {
        routing::on(filter, media_updated)
    }),
];

/// `POST /Library/Series/Updated?tvdbId=` (and `Added`): a scan when a
/// series has that TheTVDB id. 204.
async fn series_updated(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    if let Some(tvdb_id) = params.get("tvdbId") {
        let items = state.database.items();
        if items
            .has_provider_id(ItemKind::Series, "Tvdb", tvdb_id)
            .await?
        {
            state.scans.request_scan();
        }
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Library/Movies/Updated?imdbId=&tmdbId=` (and `Added`): a scan
/// when a movie has the IMDb id, or (without one) the TMDB id. 204.
async fn movies_updated(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let given = |name: &str| params.get(name).filter(|value| !value.trim().is_empty());
    let wanted = match (given("imdbId"), given("tmdbId")) {
        (Some(imdb_id), _) => Some(("Imdb", imdb_id)),
        (None, Some(tmdb_id)) => Some(("Tmdb", tmdb_id)),
        (None, None) => None,
    };
    if let Some((provider, id)) = wanted {
        let items = state.database.items();
        if items.has_provider_id(ItemKind::Movie, provider, id).await? {
            state.scans.request_scan();
        }
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Library/Media/Updated` (`PostUpdatedMedia`): a scan when a
/// path is in a library's media folders; 400 for an update without a
/// path or with an empty one (`ArgumentException.ThrowIfNullOrEmpty`).
/// 204.
async fn media_updated(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    body: Result<JsonBody<MediaUpdateInfoDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("dto"))?;
    let mut paths = Vec::new();
    for update in body.updates {
        let path = update
            .path
            .filter(|path| !path.is_empty())
            .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?;
        paths.push(path);
    }
    let libraries = state.database.libraries().shared().await?;
    let in_a_library = paths.iter().any(|path| {
        libraries.iter().any(|library| {
            library
                .options
                .path_infos
                .iter()
                .any(|info| Path::new(path).starts_with(&info.path))
        })
    });
    if in_a_library {
        state.scans.request_scan();
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
