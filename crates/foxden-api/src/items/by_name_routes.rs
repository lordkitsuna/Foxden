//! `GenresController`, `MusicGenresController`, `StudiosController` and
//! `PersonsController`: the by-name items the user's items use, and one
//! by name.

use std::collections::HashMap;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::PeopleQuery;
use foxden_db::TotalCount;
use foxden_db::UsedBy;
use foxden_db::UserDetails;
use foxden_db::ValueFilters;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::enums::ItemFilter;
use foxden_model::generated::objects::BaseItemDto;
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

/// The by-name list and item routes.
pub const BY_NAME_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Genres",
        endpoint: |filter| routing::on(filter, get_genres),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Genres/{genreName}",
        endpoint: |filter| routing::on(filter, get_genre),
    },
    ApiRoute {
        method: Method::GET,
        path: "/MusicGenres",
        endpoint: |filter| routing::on(filter, get_music_genres),
    },
    ApiRoute {
        method: Method::GET,
        path: "/MusicGenres/{genreName}",
        endpoint: |filter| routing::on(filter, get_music_genre),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Studios",
        endpoint: |filter| routing::on(filter, get_studios),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Studios/{name}",
        endpoint: |filter| routing::on(filter, get_studio),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Persons",
        endpoint: |filter| routing::on(filter, get_persons),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Artists",
        endpoint: |filter| routing::on(filter, get_artists),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Artists/AlbumArtists",
        endpoint: |filter| routing::on(filter, get_album_artists),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Artists/{name}",
        endpoint: |filter| routing::on(filter, get_artist_by_name),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Persons/{name}",
        endpoint: |filter| routing::on(filter, get_person),
    },
];

/// `GET /Genres`: genres, or music genres under a music library.
async fn get_genres(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let result = by_name_list(&state, &authorized, &params, ListKind::Genres).await?;
    negotiation.json(&result)
}

/// `GET /MusicGenres`.
async fn get_music_genres(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let result = by_name_list(&state, &authorized, &params, ListKind::MusicGenres).await?;
    negotiation.json(&result)
}

/// `GET /Studios`.
async fn get_studios(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let result = by_name_list(&state, &authorized, &params, ListKind::Studios).await?;
    negotiation.json(&result)
}

/// `GET /Artists`: artists the matching items credit (`Artist` values).
async fn get_artists(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let result = by_name_list(&state, &authorized, &params, ListKind::Artists).await?;
    negotiation.json(&result)
}

/// `GET /Artists/AlbumArtists`: album artists (`AlbumArtist` values).
async fn get_album_artists(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let result = by_name_list(&state, &authorized, &params, ListKind::AlbumArtists).await?;
    negotiation.json(&result)
}

/// `GET /Artists/{name}` (`GetArtistByName`): the library artist with
/// exactly that name (a folder one first), else the by-name artist.
async fn get_artist_by_name(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let named = state
        .database
        .items()
        .artists_named(std::slice::from_ref(&name))
        .await?;
    let ids: Vec<ItemId> = named.iter().map(|artist| artist.id).collect();
    let mut artists = Vec::new();
    // Library artists the user may see (Jellyfin does not check: a
    // restricted user could read any library's artist).
    for artist in state.database.items().get_many(&ids).await? {
        if item_list::visible_to_request(&state, &authorized.auth, artist.id)
            .await?
            .is_some()
        {
            artists.push(artist);
        }
    }
    // `OrderBy(i => i.IsAccessedByName ? 1 : 0)`: folders first.
    artists.sort_by_key(|artist| artist.links.parent_id.is_none());
    let artist = match artists.into_iter().next() {
        Some(artist) => artist,
        None => {
            let settings = by_name_settings(&state);
            match item_list::item(&state, settings.id(ItemKind::MusicArtist, &name)).await? {
                Some(artist) => artist,
                None => settings.unsaved(ItemKind::MusicArtist, &name),
            }
        }
    };
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    let mut dtos = item_list::item_dtos(&state, &[artist], &options, user.as_ref()).await?;
    negotiation.json(&dtos.pop())
}

/// Which list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Genres,
    MusicGenres,
    Studios,
    /// Artists (`Artist` values).
    Artists,
    /// Album artists (`AlbumArtist` values).
    AlbumArtists,
}

impl ListKind {
    /// The value kinds the list's names come from.
    const fn value_kind(self) -> &'static str {
        match self {
            Self::Genres | Self::MusicGenres => "Genre",
            Self::Studios => "Studio",
            Self::Artists => "Artist",
            Self::AlbumArtists => "AlbumArtist",
        }
    }

    const fn is_artists(self) -> bool {
        matches!(self, Self::Artists | Self::AlbumArtists)
    }
}

/// `GetItemValues` through the controllers: the by-name items used by
/// the items the user may see (under `parentId`), filtered, sorted and
/// paged as asked, with item counts when `includeItemTypes` is sent.
async fn by_name_list(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    params: &QueryParams,
    list: ListKind,
) -> Result<BaseItemDtoQueryResult, ApiError> {
    let user = user_checks::query_user(state, &authorized.auth.info, params).await?;
    let mut options = DtoOptions::from_query(params, authorized.auth.info.client.as_deref())?;
    // Only the artist lists honour `enableUserData`.
    if !list.is_artists() {
        options.enable_user_data = false;
    }
    let include: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
    let mut items = matching_items(params, user.as_ref(), &include, list);
    let mut kind = match list {
        ListKind::Genres => ItemKind::Genre,
        ListKind::MusicGenres => ItemKind::MusicGenre,
        ListKind::Studios => ItemKind::Studio,
        ListKind::Artists | ListKind::AlbumArtists => ItemKind::MusicArtist,
    };
    if let Some(parent_id) = items_request::optional_guid(params, "parentId")? {
        let parent_id = ItemId::from_uuid(parent_id);
        match item_list::parent(state, user.as_ref(), parent_id).await? {
            Some(parent) if parent.is_folder => {
                items.ancestor_ids = vec![parent.id];
                if list == ListKind::Genres && is_music_library(state, &parent).await? {
                    kind = ItemKind::MusicGenre;
                }
            }
            _ => items.ids = vec![parent_id],
        }
    }
    let value_kinds = vec![list.value_kind().to_owned()];
    let start_index = params.optional::<i32>("startIndex")?;
    let used_by = UsedBy {
        items: Box::new(items.clone()),
        value_kinds: value_kinds.clone(),
    };
    let mut query = list_query(params, user.as_ref(), kind, used_by)?;
    query.lists = options.item_lists();
    if list.is_artists() {
        add_artist_filters(state, params, &mut query)?;
    }
    let page = state.database.items().query(&query).await?;
    let mut dtos = item_list::item_dtos(state, &page.items, &options, user.as_ref()).await?;
    if !include.is_empty() {
        add_counts(state, &items, &value_kinds, &page.items, &mut dtos).await?;
    }
    Ok(BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: page
            .total_record_count
            .and_then(|total| i32::try_from(total).ok())
            .unwrap_or_else(|| i32::try_from(dtos.len()).unwrap_or(i32::MAX)),
        items: dtos,
    })
}

/// The items whose values count: what the user may see, of the kinds
/// and (artist lists) media types asked for.
fn matching_items(
    params: &QueryParams,
    user: Option<&UserDetails>,
    include: &[BaseItemKind],
    list: ListKind,
) -> ItemQuery {
    let mut items = ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        include_kinds: items_request::kinds(include),
        exclude_kinds: items_request::kinds(&params.comma_list("excludeItemTypes")),
        ..ItemQuery::default()
    };
    if list.is_artists() {
        items.media_types = params
            .comma_list::<String>("mediaTypes")
            .iter()
            .filter_map(|name| items_request::named(MediaType::ALL, name, |kind| kind.as_str()))
            .collect();
    }
    items
}

/// The by-name items of `kind` used as `used_by` says, with the
/// request's filters, sort and paging.
fn list_query(
    params: &QueryParams,
    user: Option<&UserDetails>,
    kind: ItemKind,
    used_by: UsedBy,
) -> Result<ItemQuery, ApiError> {
    let start_index = params.optional::<i32>("startIndex")?;
    Ok(ItemQuery {
        user_id: user.map(|user| user.id),
        include_kinds: vec![kind],
        is_favorite: params.optional_bool("isFavorite")?,
        search_term: params.get("searchTerm").map(str::to_owned),
        name_starts_with: params.get("nameStartsWith").map(str::to_owned),
        name_starts_with_or_greater: params.get("nameStartsWithOrGreater").map(str::to_owned),
        name_less_than: params.get("nameLessThan").map(str::to_owned),
        sort: items_request::sort_specs(params),
        start_index: items_request::page_start(start_index),
        limit: items_request::page_limit(params.optional("limit")?),
        total_count: match params.optional_bool("enableTotalRecordCount")? {
            Some(false) => TotalCount::Skip,
            _ => TotalCount::Include,
        },
        used_by: Some(used_by),
        ..ItemQuery::default()
    })
}

/// The artist lists' filters on the artists themselves (Jellyfin's outer
/// query): genres, studios, tags, official ratings, years and the
/// `filters` that concern user data. Person filters and
/// `minCommunityRating` are accepted and, as in Jellyfin, unused.
fn add_artist_filters(
    state: &AppState,
    params: &QueryParams,
    query: &mut ItemQuery,
) -> Result<(), ApiError> {
    let values = items_request::value_filters(params);
    query.values = ValueFilters {
        genres: values.genres,
        genre_ids: values.genre_ids,
        tags: values.tags,
        studios: values.studios,
        studio_ids: values.studio_ids,
        ..ValueFilters::default()
    };
    let country = state.config.server().metadata_country_code.clone();
    let ratings = items_request::rating_filters(params, &country)?;
    query.ratings.official_ratings = ratings.official_ratings;
    query.years = params.comma_list("years");
    for filter in params.comma_list::<ItemFilter>("filters") {
        match filter {
            ItemFilter::Dislikes => query.is_liked = Some(false),
            ItemFilter::Likes => query.is_liked = Some(true),
            ItemFilter::IsFavorite => query.is_favorite = Some(true),
            ItemFilter::IsFavoriteOrLikes => query.is_favorite_or_liked = Some(true),
            ItemFilter::IsPlayed => query.is_played = Some(true),
            ItemFilter::IsUnplayed => query.is_played = Some(false),
            _ => {}
        }
    }
    Ok(())
}

/// Whether `parent` is a music or music video library.
async fn is_music_library(state: &AppState, parent: &Item) -> Result<bool, ApiError> {
    if parent.kind != ItemKind::CollectionFolder {
        return Ok(false);
    }
    let types = item_list::collection_types(state).await?;
    Ok(matches!(
        types.get(&parent.id),
        Some(CollectionType::Music | CollectionType::Musicvideos)
    ))
}

/// Per entry: how many of the matching items of each kind use it.
async fn add_counts(
    state: &AppState,
    items: &ItemQuery,
    value_kinds: &[String],
    page: &[Item],
    dtos: &mut [BaseItemDto],
) -> Result<(), ApiError> {
    let clean: Vec<String> = page
        .iter()
        .map(|item| foxden_core::clean_name(&item.names.name))
        .collect();
    let mut counts: HashMap<String, HashMap<ItemKind, i64>> = HashMap::new();
    for count in state
        .database
        .items()
        .value_counts(items, value_kinds, &clean)
        .await?
    {
        counts
            .entry(count.clean_value)
            .or_default()
            .insert(count.kind, count.items);
    }
    for (dto, name) in dtos.iter_mut().zip(&clean) {
        let by_kind = counts.get(name);
        let count = |kind: ItemKind| {
            let value = by_kind
                .and_then(|kinds| kinds.get(&kind))
                .copied()
                .unwrap_or(0);
            Some(i32::try_from(value).unwrap_or(i32::MAX))
        };
        dto.series_count = count(ItemKind::Series);
        dto.episode_count = count(ItemKind::Episode);
        dto.movie_count = count(ItemKind::Movie);
        dto.trailer_count = count(ItemKind::Trailer);
        dto.album_count = count(ItemKind::MusicAlbum);
        dto.song_count = count(ItemKind::Audio);
        dto.artist_count = count(ItemKind::MusicArtist);
        dto.program_count = count(ItemKind::LiveTvProgram);
        let total: i64 = by_kind.map_or(0, |kinds| kinds.values().sum());
        dto.child_count = Some(i32::try_from(total).unwrap_or(i32::MAX));
    }
    Ok(())
}

/// `GET /Persons`: people credited on the library's items, by name.
async fn get_persons(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let filters: Vec<ItemFilter> = params.comma_list("filters");
    let favorite = params
        .optional_bool("isFavorite")?
        .or_else(|| filters.contains(&ItemFilter::IsFavorite).then_some(true));
    let appears_in = items_request::optional_guid(&params, "appearsInItemId")?
        .filter(|id| !id.is_nil())
        .map(ItemId::from_uuid);
    // The credits of an item the caller may not see are not listed
    // (Jellyfin lists them); an API key sees every item.
    let hidden = match (&user, appears_in) {
        (Some(user), Some(id)) => !item_list::is_visible_id(&state, user, id).await?,
        (None, Some(_)) => !authorized.auth.info.is_api_key,
        (_, None) => false,
    };
    if hidden {
        return negotiation.json(&BaseItemDtoQueryResult {
            start_index: 0,
            total_record_count: 0,
            items: Vec::new(),
        });
    }
    let query = PeopleQuery {
        kinds: params.comma_list("personTypes"),
        exclude_kinds: params.comma_list("excludePersonTypes"),
        appears_in,
        name_contains: params
            .get("searchTerm")
            .filter(|term| !term.trim().is_empty())
            .map(str::to_owned),
        favorite: user
            .as_ref()
            .zip(favorite)
            .map(|(user, favorite)| (user.id, favorite)),
        limit: params
            .optional::<i32>("limit")?
            .map_or(0, |limit| u32::try_from(limit).unwrap_or(0)),
    };
    let people = state.database.items().people_names(&query).await?;
    let ids: Vec<ItemId> = people.iter().map(|person| person.id).collect();
    let people = state
        .database
        .items()
        .get_many_with(&ids, options.item_lists())
        .await?;
    let items = item_list::item_dtos(&state, &people, &options, user.as_ref()).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: 0,
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
    })
}

/// `GET /Genres/{genreName}`.
async fn get_genre(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let dto = by_name_item(&state, &authorized, &params, ItemKind::Genre, &name).await?;
    negotiation.json(&dto)
}

/// `GET /MusicGenres/{genreName}`.
async fn get_music_genre(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let dto = by_name_item(&state, &authorized, &params, ItemKind::MusicGenre, &name).await?;
    negotiation.json(&dto)
}

/// `GET /Studios/{name}`.
async fn get_studio(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let dto = by_name_item(&state, &authorized, &params, ItemKind::Studio, &name).await?;
    negotiation.json(&dto)
}

/// `GET /Persons/{name}`.
async fn get_person(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let dto = by_name_item(&state, &authorized, &params, ItemKind::Person, &name).await?;
    negotiation.json(&dto)
}

/// One by-name item with every field: `Get<Kind>(name)`, which creates it
/// when missing (we answer with the item it would be, unsaved). A name
/// with `-` (a slug) is first looked up with `-` read as `&`, `/` or `?`;
/// Jellyfin stops there (an empty genre, a 404 music genre), we then try
/// the name as written.
async fn by_name_item(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    params: &QueryParams,
    kind: ItemKind,
    name: &str,
) -> Result<BaseItemDto, ApiError> {
    let user = user_checks::query_user(state, &authorized.auth.info, params).await?;
    let item = find_by_name(state, kind, name).await?;
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    let mut dtos = item_list::item_dtos(state, &[item], &options, user.as_ref()).await?;
    Ok(dtos.pop().unwrap_or_default())
}

/// `Get<Kind>(name)`: the stored by-name item, or the one it would be
/// (unsaved); see [`by_name_item`] for slugs.
///
/// # Errors
/// A query fails.
pub async fn find_by_name(state: &AppState, kind: ItemKind, name: &str) -> Result<Item, ApiError> {
    let settings = by_name_settings(state);
    let mut found = None;
    if matches!(kind, ItemKind::Genre | ItemKind::MusicGenre) && name.contains('-') {
        for replacement in ['&', '/', '?'] {
            let candidate = name.replace('-', &replacement.to_string());
            if let Some(item) = item_list::item(state, settings.id(kind, &candidate)).await? {
                found = Some(item);
                break;
            }
        }
    }
    let id = match kind {
        // A person keeps the id their name was stored with.
        ItemKind::Person => match state.database.items().person_id(name).await? {
            Some(id) => id,
            None => settings.id(kind, name),
        },
        _ => settings.id(kind, name),
    };
    let item = match found {
        Some(item) => item,
        None => match item_list::item(state, id).await? {
            Some(item) => item,
            None => settings.unsaved(kind, name),
        },
    };
    Ok(item)
}

/// Where by-name ids come from.
struct ByNameIds {
    data_dir: std::path::PathBuf,
    case: PathCase,
}

impl ByNameIds {
    fn id(&self, kind: ItemKind, name: &str) -> ItemId {
        match kind {
            ItemKind::Genre => foxden_core::genre_id(name, &self.data_dir, self.case),
            ItemKind::MusicGenre => foxden_core::music_genre_id(name, &self.data_dir, self.case),
            ItemKind::Studio => foxden_core::studio_id(name, &self.data_dir, self.case),
            ItemKind::Person => foxden_core::person_id(name, &self.data_dir, self.case),
            _ => foxden_core::artist_id(name, &self.data_dir, self.case),
        }
    }

    /// The by-name item `name` would be, not stored.
    fn unsaved(&self, kind: ItemKind, name: &str) -> Item {
        let mut item = Item::new(self.id(kind, name), kind, name);
        item.path = foxden_core::by_name_path(kind, name, &self.data_dir)
            .map(|path| path.to_string_lossy().into_owned());
        item.is_folder = kind == ItemKind::MusicArtist;
        item
    }
}

fn by_name_settings(state: &AppState) -> ByNameIds {
    ByNameIds {
        data_dir: state.environment.paths.data_dir.clone(),
        case: state.config.by_name_path_case(),
    }
}
