//! `InstantMixController` with `MusicManager`: up to 200 random songs
//! sharing the music genres of a song, album, artist, playlist, folder or
//! genre.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_db::ValueFilters;
use foxden_model::generated::objects::BaseItemDtoQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

/// The instant mix routes.
pub const INSTANT_MIX_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Songs/{itemId}/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_item),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Albums/{itemId}/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_item),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Playlists/{itemId}/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_item),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Artists/{itemId}/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_item),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_item),
    },
    ApiRoute {
        method: Method::GET,
        path: "/MusicGenres/{name}/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_genre_name),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Artists/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_id),
    },
    ApiRoute {
        method: Method::GET,
        path: "/MusicGenres/InstantMix",
        endpoint: |filter| routing::on(filter, mix_from_id),
    },
];

/// The item routes: whatever the path says, the mix follows the item's
/// kind (`GetInstantMixFromItem`).
async fn mix_from_item(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let item_id = ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?);
    respond_for_item(&state, &authorized, &negotiation, &params, item_id).await
}

/// `/Artists/InstantMix?id=` (obsolete) and `/MusicGenres/InstantMix?id=`.
async fn mix_from_id(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let raw = params.required("id")?;
    let id = ItemId::from_uuid(user_checks::route_guid("id", raw)?);
    respond_for_item(&state, &authorized, &negotiation, &params, id).await
}

/// `/MusicGenres/{name}/InstantMix`: songs of that music genre.
async fn mix_from_genre_name(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = request_user(&state, &authorized, &params).await?;
    let songs = mix_from_genres(&state, user.as_ref(), vec![name]).await?;
    respond(
        &state,
        &authorized,
        &negotiation,
        &params,
        user.as_ref(),
        songs,
    )
    .await
}

async fn respond_for_item(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    negotiation: &Negotiation,
    params: &QueryParams,
    id: ItemId,
) -> Result<Response, ApiError> {
    let user = request_user(state, authorized, params).await?;
    let item = match &user {
        Some(user) => item_list::visible_item(state, user, id).await?,
        None => item_list::item(state, id).await?,
    };
    let Some(item) = item else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let songs = mix_from(state, user.as_ref(), &item).await?;
    respond(state, authorized, negotiation, params, user.as_ref(), songs).await
}

/// `QueryResult(0, all, first limit)`.
async fn respond(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    negotiation: &Negotiation,
    params: &QueryParams,
    user: Option<&UserDetails>,
    mut songs: Vec<Item>,
) -> Result<Response, ApiError> {
    let total = songs.len();
    if let Some(limit) = params.optional::<i32>("limit")? {
        songs.truncate(usize::try_from(limit).unwrap_or(0));
    }
    let options = DtoOptions::from_query(params, authorized.auth.info.client.as_deref())?;
    let items = item_list::item_dtos(state, &songs, &options, user).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: 0,
        total_record_count: i32::try_from(total).unwrap_or(i32::MAX),
        items,
    })
}

/// `MusicManager.GetInstantMixFromItem`.
///
/// # Errors
/// A query fails.
pub async fn mix_from(
    state: &AppState,
    user: Option<&UserDetails>,
    item: &Item,
) -> Result<Vec<Item>, ApiError> {
    match item.kind {
        ItemKind::MusicGenre => mix_from_genres(state, user, vec![item.names.name.clone()]).await,
        ItemKind::Playlist | ItemKind::MusicAlbum | ItemKind::MusicArtist => {
            mix_from_genres(state, user, item.values.genres.clone()).await
        }
        ItemKind::Audio => {
            let mix = mix_from_genres(state, user, item.values.genres.clone()).await?;
            let mut songs = vec![item.clone()];
            songs.extend(mix.into_iter().filter(|song| song.id != item.id));
            Ok(songs)
        }
        _ if item.is_folder => {
            let query = ItemQuery {
                parent: Some(ParentFilter::Descendants(item.id)),
                ..songs_query(user)
            };
            let mut genres = state
                .database
                .items()
                .distinct_values(&query, "Genre")
                .await?;
            genres.extend(item.values.genres.iter().cloned());
            mix_from_genres(state, user, genres).await
        }
        _ => Ok(Vec::new()),
    }
}

/// `GetInstantMixFromGenres`: up to 200 random songs with one of the
/// genres. Blank names have no genre item and drop out; with no genre left
/// Jellyfin applies no genre filter, so the mix is any 200 songs.
async fn mix_from_genres(
    state: &AppState,
    user: Option<&UserDetails>,
    mut genres: Vec<String>,
) -> Result<Vec<Item>, ApiError> {
    genres.retain(|name| !name.trim().is_empty());
    let query = ItemQuery {
        values: ValueFilters {
            genres,
            ..ValueFilters::default()
        },
        sort: vec![SortSpec {
            field: ItemSortField::Random,
            direction: SortDirection::Ascending,
        }],
        limit: Some(200),
        ..songs_query(user)
    };
    Ok(state.database.items().query(&query).await?.items)
}

/// Songs the user may see.
fn songs_query(user: Option<&UserDetails>) -> ItemQuery {
    ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        include_kinds: vec![ItemKind::Audio],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    }
}

/// The requested user (or the caller); none for an API key or an
/// unknown user.
async fn request_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    params: &QueryParams,
) -> Result<Option<UserDetails>, ApiError> {
    let requested = items_request::optional_guid(params, "userId")?;
    let id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    if id.is_nil() {
        return Ok(None);
    }
    user_checks::find_user(state, id).await
}
