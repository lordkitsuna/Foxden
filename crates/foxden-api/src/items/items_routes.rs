//! `ItemsController` (`Jellyfin.Api/Controllers/ItemsController.cs`):
//! listing items, `GET /Items` and `GET /Users/{userId}/Items`.

use std::collections::HashMap;
use std::collections::HashSet;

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
use foxden_db::ItemLists;
use foxden_db::ItemPage;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::UserDetails;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::objects::BaseItemDtoQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::ItemsRequest;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::item_list;
use crate::items::items_request;
use crate::items::tv_shows_routes;
use crate::users::user_checks;

/// The item list routes.
pub const ITEMS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Items",
    endpoint: |filter| routing::on(filter, get_items),
}];

/// `GET /Trailers` (`TrailersController`): `GET /Items` for trailers.
pub const TRAILERS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Trailers",
    endpoint: |filter| routing::on(filter, get_trailers),
}];

/// `GET /Users/{userId}/Items`: obsolete and left out of the spec
/// (`ApiExplorerSettings(IgnoreApi = true)`), still served.
pub const HIDDEN_ITEMS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Users/{userId}/Items",
    endpoint: |filter| routing::on(filter, get_items_by_user),
}];

/// `GET /Items` (`[Authorize]`): items matching the query, as
/// `BaseItemDtoQueryResult`.
async fn get_items(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let country = state.config.server().metadata_country_code.clone();
    let request = ItemsRequest::from_query(&params, &country)?;
    list_items(&state, &authorized, &negotiation, &params, request).await
}

/// `GET /Trailers`: `GetItems` with the kinds set to `Trailer` (the
/// request's `includeItemTypes` and `indexNumber` are not passed on).
async fn get_trailers(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let country = state.config.server().metadata_country_code.clone();
    let mut request = ItemsRequest::from_query(&params, &country)?;
    request.query.include_kinds = vec![ItemKind::Trailer];
    request.query.index_number = None;
    // The BoxSet rule of `GetItems` looks at the kinds it is given.
    request.parent_id = items_request::optional_guid(&params, "parentId")?;
    list_items(&state, &authorized, &negotiation, &params, request).await
}

/// `GET /Users/{userId}/Items` (obsolete): `GET /Items` for `userId`.
async fn get_items_by_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let country = state.config.server().metadata_country_code.clone();
    let mut request = ItemsRequest::from_query(&params, &country)?;
    request.user_id = Some(user_id).filter(|id| !id.is_nil());
    list_items(&state, &authorized, &negotiation, &params, request).await
}

/// The controller's `GetItems` after binding.
async fn list_items(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    negotiation: &Negotiation,
    params: &QueryParams,
    mut request: ItemsRequest,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let user = request_user(state, authorized, request.user_id).await?;
    if !info.is_api_key && user.is_none() {
        return user_checks::status_text(
            negotiation,
            StatusCode::BAD_REQUEST,
            "userId is required",
        );
    }
    let mut options = DtoOptions::from_query(params, info.client.as_deref())?;
    if user
        .as_ref()
        .is_some_and(|user| !user.preference("AllowedTags").is_empty())
    {
        options.add_field(ItemFields::Tags);
    }
    let restrictions = Some(ContentRestrictions::for_viewer(user.as_ref()));
    request.query.user_id = user.as_ref().map(|user| user.id);
    request.query.restrictions = restrictions;
    request.query.lists = options.item_lists();
    let page = match find_items(state, user.as_ref(), &mut request).await? {
        Listing::Items(page) => page,
        Listing::NotPermitted { user, library } => {
            let text = format!("{user} is not permitted to access Library {library}.");
            return user_checks::status_text(negotiation, StatusCode::UNAUTHORIZED, &text);
        }
    };
    let total = page.total_record_count;
    let items = item_list::item_dtos(state, &page.items, &options, user.as_ref()).await?;
    let result = BaseItemDtoQueryResult {
        start_index: request.start_index.unwrap_or(0),
        total_record_count: total
            .and_then(|total| i32::try_from(total).ok())
            .unwrap_or_else(|| i32::try_from(items.len()).unwrap_or(i32::MAX)),
        items,
    };
    negotiation.json(&result)
}

/// `RequestHelpers.GetUserId` and the user lookup: another user's items
/// need an administrator (403); an unknown user is 404.
async fn request_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    requested: Option<uuid::Uuid>,
) -> Result<Option<UserDetails>, ApiError> {
    let id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    if id.is_nil() {
        return Ok(None);
    }
    match user_checks::find_user(state, id).await? {
        Some(user) => Ok(Some(user)),
        None => Err(ApiError::Exception(StatusCode::NOT_FOUND)),
    }
}

/// The items, or the library the user may not see.
enum Listing {
    Items(ItemPage),
    NotPermitted { user: String, library: String },
}

/// The parent, its visibility and the query (`GetItems` from
/// `GetParentItem` on).
async fn find_items(
    state: &AppState,
    user: Option<&UserDetails>,
    request: &mut ItemsRequest,
) -> Result<Listing, ApiError> {
    let Some(parent) = parent_item(state, user, request.parent_id).await? else {
        return Ok(Listing::Items(empty_page()));
    };
    let is_user_root = parent.kind == ItemKind::UserRootFolder;
    if let Some(user) = user
        && !is_user_root
        && !item_list::visible(state, user, &parent).await?
    {
        return Ok(Listing::NotPermitted {
            user: user.username.clone(),
            library: parent.names.name.clone(),
        });
    }
    // Listing a non-folder lists the user's libraries.
    let folder = if parent.is_folder {
        Some(parent.id)
    } else {
        item_list::root_id(state, ItemKind::UserRootFolder).await?
    };
    let collapse = collapsed_kinds(state, request, &parent, user.is_some());
    let query = &mut request.query;
    if query.ids.is_empty() && matches!(parent.kind, ItemKind::Playlist | ItemKind::BoxSet) {
        return Ok(Listing::Items(linked_items(state, &parent, query).await?));
    }
    if !request.recursive && query.ids.is_empty() && is_user_root {
        // The user's libraries, unfiltered and unpaged (`GetChildren`).
        let libraries = ItemQuery {
            user_id: query.user_id,
            restrictions: query.restrictions.take(),
            parent: Some(ParentFilter::Children(parent.id)),
            lists: query.lists,
            ..ItemQuery::default()
        };
        return Ok(Listing::Items(
            state.database.items().query(&libraries).await?,
        ));
    }
    // The parent as stored (a playlists view is the playlists folder).
    let parent_id = request.parent_id.map(|_| parent.id);
    query.parent = match (request.recursive, query.ids.is_empty()) {
        (true, _) => parent_id.map(ParentFilter::Descendants),
        (false, false) => parent_id.map(ParentFilter::Children),
        (false, true) => folder.map(ParentFilter::Children),
    };
    if let Some(kinds) = collapse {
        return Ok(Listing::Items(
            collapsed_page(state, query, user, &kinds).await?,
        ));
    }
    // `FilterForAdjacency`, the last filter, needs the whole result before
    // paging.
    let whole = request.adjacent_to.is_some();
    let start = if whole {
        std::mem::take(&mut query.start_index)
    } else {
        0
    };
    let limit = if whole { query.limit.take() } else { None };
    let mut page = state.database.items().query(query).await?;
    if query.sort.is_empty() && query.ids.len() > 1 {
        item_list::sort_by_request(&mut page.items, &query.ids);
    }
    if let Some(adjacent) = request.adjacent_to {
        page.items = tv_shows_routes::adjacent_items(page.items, adjacent);
        page_in_memory(&mut page, start, limit);
    }
    Ok(Listing::Items(page))
}

/// Pages `page`, whose items are the whole result, from `start` for at
/// most `limit` items; its total (when wanted) is the whole count.
fn page_in_memory(page: &mut ItemPage, start: u32, limit: Option<u32>) {
    let total = page.items.len();
    let start = usize::try_from(start).unwrap_or(usize::MAX);
    page.items.drain(..start.min(total));
    if let Some(limit) = limit {
        page.items
            .truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    if page.total_record_count.is_some() {
        page.total_record_count = Some(i64::try_from(total).unwrap_or(i64::MAX));
    }
}

/// `GetParentItem`: the named parent (400 when unknown), else the user
/// root for a user or the root folder; `None` before anything is scanned.
/// Only read (its kind, name and id), so loaded without its lists.
async fn parent_item(
    state: &AppState,
    user: Option<&UserDetails>,
    parent_id: Option<uuid::Uuid>,
) -> Result<Option<Item>, ApiError> {
    let root = match parent_id {
        Some(id) => {
            return item_list::parent(state, user, ItemId::from_uuid(id))
                .await?
                .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))
                .map(Some);
        }
        None if user.is_some() => ItemKind::UserRootFolder,
        None => ItemKind::AggregateFolder,
    };
    item_list::root_with(state, root, ItemLists::BASIC).await
}

/// A playlist's or collection's items (`Playlist.GetChildren`: only
/// playable ones, in playlist order unless sorted; `BoxSet.GetChildren`:
/// by its `DisplayOrder` unless sorted, `Default` in the order they were
/// added). Jellyfin re-sorts a collection by its `DisplayOrder` even when
/// the request sorts; we keep the request's.
async fn linked_items(
    state: &AppState,
    parent: &Item,
    query: &mut ItemQuery,
) -> Result<ItemPage, ApiError> {
    let children = state.database.linked_children().children(parent.id).await?;
    if children.is_empty() {
        return Ok(empty_page());
    }
    query.ids.clone_from(&children);
    query.parent = None;
    let repository = state.database.items();
    if parent.kind == ItemKind::BoxSet {
        if query.sort.is_empty() {
            let display_order = parent
                .box_set
                .as_ref()
                .and_then(|box_set| box_set.display_order.as_deref());
            if let Some(field) = items_request::display_order_sort(display_order) {
                query.sort = vec![SortSpec {
                    field,
                    direction: SortDirection::Ascending,
                }];
            }
        }
    } else {
        query.is_folder = Some(false);
    }
    if !query.sort.is_empty() {
        return Ok(repository.query(query).await?);
    }
    // The order of the list: page after ordering.
    let start = std::mem::take(&mut query.start_index);
    let limit = query.limit.take();
    let mut page = repository.query(query).await?;
    item_list::sort_by_request(&mut page.items, &children);
    page_in_memory(&mut page, start, limit);
    Ok(page)
}

/// The kinds to hide behind their collections (`CollapseBoxSetItems`,
/// `CollapseBoxSetItemsIfNeeded`, `PostFilterAndSort`), or `None`: only
/// for a user, only the kinds the server groups
/// (`EnableGroupingMoviesIntoCollections`,
/// `EnableGroupingShowsIntoCollections`); never inside collections,
/// seasons, albums and artists, nor for id lists and searches; as
/// `collapseBoxSetItems` asks or, without it, for queries that may list a
/// grouped kind; and only without the filters `AllowBoxSetCollapsing`
/// refuses.
fn collapsed_kinds(
    state: &AppState,
    request: &ItemsRequest,
    parent: &Item,
    has_user: bool,
) -> Option<Vec<ItemKind>> {
    let inside = [
        ItemKind::BoxSet,
        ItemKind::Season,
        ItemKind::MusicAlbum,
        ItemKind::MusicArtist,
    ];
    if !has_user || inside.contains(&parent.kind) {
        return None;
    }
    let query = &request.query;
    let mut asked = request.collapse_box_set_items;
    if !query.ids.is_empty() || query.search_term.is_some() {
        asked = Some(false);
    }
    let config = state.config.server();
    let movies = config.enable_grouping_movies_into_collections;
    let series = config.enable_grouping_shows_into_collections;
    let lists = |kind| query.include_kinds.is_empty() || query.include_kinds.contains(&kind);
    let wanted = asked.unwrap_or_else(|| {
        (lists(ItemKind::Movie) && movies) || (lists(ItemKind::Series) && series)
    });
    if !wanted || !allows_collapsing(query) {
        return None;
    }
    let mut kinds = Vec::new();
    if movies {
        kinds.push(ItemKind::Movie);
    }
    if series {
        kinds.push(ItemKind::Series);
    }
    (!kinds.is_empty()).then_some(kinds)
}

/// `AllowBoxSetCollapsing`: none of the filters that would make
/// collections misleading, and no sort by rating or runtime. Studio
/// names count as studio ids (Jellyfin turns `studios` into `StudioIds`).
fn allows_collapsing(query: &ItemQuery) -> bool {
    let flags = [
        query.is_favorite,
        query.is_favorite_or_liked,
        query.is_liked,
        query.is_played,
        query.is_resumable,
        query.is_folder,
        query.is_locked,
        query.presence.has_imdb_id,
        query.presence.has_tmdb_id,
        query.presence.has_overview,
        query.presence.has_trailer,
        query.presence.has_special_feature,
        query.presence.has_theme_song,
        query.presence.has_theme_video,
        query.ratings.has_official_rating,
        query.ratings.has_parental_rating,
        query.video.has_subtitles,
        query.video.is_3d,
        query.video.is_4k,
        query.video.is_hd,
        query.video.is_placeholder,
    ];
    let values = &query.values;
    let sorts_by_rating_or_runtime = query.sort.iter().any(|spec| {
        matches!(
            spec.field,
            ItemSortField::CommunityRating | ItemSortField::CriticRating | ItemSortField::Runtime
        )
    });
    flags.iter().all(Option::is_none)
        && query.years.is_empty()
        && query.image_types.is_empty()
        && query.video.video_types.is_empty()
        && query.ratings.official_ratings.is_empty()
        && values.genres.is_empty()
        && values.genre_ids.is_empty()
        && values.tags.is_empty()
        && values.studios.is_empty()
        && values.studio_ids.is_empty()
        && values.person_ids.is_empty()
        && values.person.is_none()
        && !sorts_by_rating_or_runtime
}

/// The page with movies and series in the user's collections replaced by
/// the collections (`CollapseItemsWithinBoxSets`): each collection once,
/// where its first item was; paged after collapsing.
async fn collapsed_page(
    state: &AppState,
    query: &mut ItemQuery,
    user: Option<&UserDetails>,
    kinds: &[ItemKind],
) -> Result<ItemPage, ApiError> {
    let start = usize::try_from(std::mem::take(&mut query.start_index)).unwrap_or(usize::MAX);
    let limit = query.limit.take();
    let repository = state.database.items();
    let page = repository.query(query).await?;
    let collections = ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        include_kinds: vec![ItemKind::BoxSet],
        total_count: foxden_db::TotalCount::Skip,
        lists: query.lists,
        ..ItemQuery::default()
    };
    let collections = repository.query(&collections).await?.items;
    let ids: Vec<ItemId> = collections.iter().map(|collection| collection.id).collect();
    let links = state.database.linked_children().links(&ids).await?;
    // Each item's collections, in link order, looked up once per item
    // (a whole library against every link otherwise).
    let by_id: HashMap<ItemId, &Item> = collections
        .iter()
        .map(|collection| (collection.id, collection))
        .collect();
    let mut collections_of: HashMap<ItemId, Vec<&Item>> = HashMap::new();
    for link in &links {
        if let Some(&collection) = by_id.get(&link.parent) {
            collections_of
                .entry(link.child)
                .or_default()
                .push(collection);
        }
    }
    let mut seen = HashSet::new();
    let mut items = Vec::with_capacity(page.items.len());
    for item in page.items {
        let containing = collections_of
            .get(&item.id)
            .filter(|_| kinds.contains(&item.kind));
        match containing {
            Some(containing) => {
                for &collection in containing {
                    if seen.insert(collection.id) {
                        items.push(collection.clone());
                    }
                }
            }
            None => {
                if seen.insert(item.id) {
                    items.push(item);
                }
            }
        }
    }
    // `SortAndPage` after collapsing: by sort name when that is the sort
    // (or none was asked); other sorts keep the query's order.
    if let Some(direction) = sort_name_direction(&query.sort) {
        items.sort_by(|left, right| {
            let order = left.names.sort_name.cmp(&right.names.sort_name);
            if direction == SortDirection::Descending {
                order.reverse()
            } else {
                order
            }
        });
    }
    let total = items.len();
    items.drain(..start.min(total));
    if let Some(limit) = limit {
        items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    Ok(ItemPage {
        items,
        total_record_count: page
            .total_record_count
            .map(|_| i64::try_from(total).unwrap_or(i64::MAX)),
    })
}

/// The direction of a sort by sort name first (no sort counts as one).
fn sort_name_direction(sort: &[SortSpec]) -> Option<SortDirection> {
    match sort.first() {
        None => Some(SortDirection::Ascending),
        Some(spec) if spec.field == ItemSortField::SortName => Some(spec.direction),
        Some(_) => None,
    }
}

/// No items (nothing scanned yet).
const fn empty_page() -> ItemPage {
    ItemPage {
        items: Vec::new(),
        total_record_count: Some(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allows(query: &str) -> bool {
        let params = QueryParams::from_query(query);
        let request = ItemsRequest::from_query(&params, "US").expect("valid");
        allows_collapsing(&request.query)
    }

    #[test]
    fn filters_and_sorts_that_refuse_collapsing() {
        assert!(allows("includeItemTypes=Movie&recursive=true"), "no filter");
        assert!(allows("sortBy=SortName,PremiereDate"), "a plain sort");
        for refused in [
            "isHd=true",
            "is4K=true",
            "hasSubtitles=false",
            "is3D=false",
            "isPlaceHolder=false",
            "videoTypes=VideoFile",
            "imageTypes=Logo",
            "studios=Warner Bros.",
            "studioIds=0123456789abcdef0123456789abcdef",
            "sortBy=CommunityRating",
            "sortBy=SortName,Runtime",
            "sortBy=CriticRating",
            "genres=Crime",
            "isFavorite=true",
        ] {
            assert!(!allows(refused), "{refused} keeps the movies");
        }
    }
}
