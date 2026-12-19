//! `ItemLookupController`: the "Identify" dialog. There are no remote
//! metadata providers (ADR 0060), so remote searches bind their query
//! and answer `[]`; applying a result sets its provider ids and queues a
//! full refresh replacing the metadata (P13.1a), which reads the NFO and
//! the path where Jellyfin would ask the remote providers.

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::MetadataRefreshMode;
use foxden_core::ProviderIds;
use foxden_core::RefreshOptions;
use foxden_library::build::RefreshScope;
use foxden_model::generated::objects::AlbumInfoRemoteSearchQuery;
use foxden_model::generated::objects::ArtistInfoRemoteSearchQuery;
use foxden_model::generated::objects::BookInfoRemoteSearchQuery;
use foxden_model::generated::objects::BoxSetInfoRemoteSearchQuery;
use foxden_model::generated::objects::ExternalIdInfo;
use foxden_model::generated::objects::MovieInfoRemoteSearchQuery;
use foxden_model::generated::objects::MusicVideoInfoRemoteSearchQuery;
use foxden_model::generated::objects::PersonLookupInfoRemoteSearchQuery;
use foxden_model::generated::objects::RemoteSearchResult;
use foxden_model::generated::objects::SeriesInfoRemoteSearchQuery;
use foxden_model::generated::objects::TrailerInfoRemoteSearchQuery;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::events::server_events;
use crate::items::item_list;
use crate::library::metadata_editor;
use crate::users::user_checks;

/// The item lookup routes.
pub const ITEM_LOOKUP_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/ExternalIdInfos",
        endpoint: |filter| routing::on(filter, external_id_infos),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/Apply/{itemId}",
        endpoint: |filter| routing::on(filter, apply_search_result),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/Book",
        endpoint: |filter| routing::on(filter, search_books),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/BoxSet",
        endpoint: |filter| routing::on(filter, search_box_sets),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/Movie",
        endpoint: |filter| routing::on(filter, search_movies),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/MusicAlbum",
        endpoint: |filter| routing::on(filter, search_albums),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/MusicArtist",
        endpoint: |filter| routing::on(filter, search_artists),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/MusicVideo",
        endpoint: |filter| routing::on(filter, search_music_videos),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/Person",
        endpoint: |filter| routing::on(filter, search_people),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/Series",
        endpoint: |filter| routing::on(filter, search_series),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/RemoteSearch/Trailer",
        endpoint: |filter| routing::on(filter, search_trailers),
    },
];

/// `GET /Items/{itemId}/ExternalIdInfos` (`GetExternalIdInfos`).
async fn external_id_infos(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?);
    let Some(item) = item_list::visible_to_request(&state, &authorized.auth, id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let infos: Vec<ExternalIdInfo> = metadata_editor::external_id_infos(&state, item.kind);
    negotiation.json(&infos)
}

/// `POST /Items/RemoteSearch/Apply/{itemId}?replaceAllImages=`
/// (`ApplySearchCriteria`): the result's provider ids replace the item's
/// (an absent list keeps them), then a full refresh replacing the
/// metadata is queued (Jellyfin runs it before answering).
async fn apply_search_result(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    RoutePath(raw_id): RoutePath<String>,
    body: Result<JsonBody<RemoteSearchResult>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?);
    let JsonBody(result) = body.map_err(|rejection| rejection.for_parameter("searchResult"))?;
    let replace_all_images = params.optional_bool("replaceAllImages")?.unwrap_or(true);
    let Some(mut item) = item_list::visible_to_request(&state, &authorized.auth, id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    if let Some(ids) = &result.provider_ids {
        let mut kept = ProviderIds::default();
        for (provider, id) in ids {
            if let Some(id) = id {
                kept.set(provider, id);
            }
        }
        item.provider_ids = kept;
        item.dates.date_last_saved = Some(Utc::now());
        state.database.items().save(&item).await?;
        server_events::item_updated(&state, &item);
    }
    state.scans.request_refresh(RefreshScope {
        root: item.id,
        options: RefreshOptions {
            metadata: MetadataRefreshMode::FullRefresh,
            images: MetadataRefreshMode::FullRefresh,
            replace_all_metadata: true,
            replace_all_images,
        },
    });
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// A remote search: the query binds (a missing `SearchInfo` is
/// Jellyfin's null dereference, a 500), and no provider answers.
fn no_results<T>(
    negotiation: &Negotiation,
    body: Result<JsonBody<T>, JsonBodyRejection>,
    has_search_info: fn(&T) -> bool,
) -> Result<Response, ApiError> {
    let JsonBody(query) = body.map_err(|rejection| rejection.for_parameter("query"))?;
    if !has_search_info(&query) {
        return Err(ApiError::Internal(
            "Object reference not set to an instance of an object.".to_owned(),
        ));
    }
    let results: Vec<RemoteSearchResult> = Vec::new();
    negotiation.json(&results)
}

/// `POST /Items/RemoteSearch/Book`.
async fn search_books(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<BookInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/BoxSet`.
async fn search_box_sets(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<BoxSetInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/Movie`.
async fn search_movies(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<MovieInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/MusicAlbum`.
async fn search_albums(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<AlbumInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/MusicArtist`.
async fn search_artists(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<ArtistInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/MusicVideo`.
async fn search_music_videos(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<MusicVideoInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/Person` (elevation).
async fn search_people(
    _: Authorized<RequiresElevation>,
    negotiation: Negotiation,
    body: Result<JsonBody<PersonLookupInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/Series`.
async fn search_series(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<SeriesInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}

/// `POST /Items/RemoteSearch/Trailer`.
async fn search_trailers(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
    body: Result<JsonBody<TrailerInfoRemoteSearchQuery>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    no_results(&negotiation, body, |query| query.search_info.is_some())
}
