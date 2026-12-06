//! `ItemsController` (`Jellyfin.Api/Controllers/ItemsController.cs`):
//! listing items, `GET /Items` and `GET /Users/{userId}/Items`.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::on;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_db::ContentRestrictions;
use jf_db::ItemPage;
use jf_db::ItemQuery;
use jf_db::ItemSortField;
use jf_db::ParentFilter;
use jf_db::SortDirection;
use jf_db::SortSpec;
use jf_db::UserDetails;
use jf_model::generated::enums::ItemFields;
use jf_model::generated::objects::BaseItemDtoQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::ItemsRequest;
use crate::Negotiation;
use crate::QueryParams;
use crate::item_list;
use crate::items_request;
use crate::user_checks;

/// The item list routes.
pub const ITEMS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Items",
    endpoint: |filter| on(filter, get_items),
}];

/// `GET /Trailers` (`TrailersController`): `GET /Items` for trailers.
pub const TRAILERS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Trailers",
    endpoint: |filter| on(filter, get_trailers),
}];

/// `GET /Users/{userId}/Items`: obsolete and left out of the spec
/// (`ApiExplorerSettings(IgnoreApi = true)`), still served.
pub const HIDDEN_ITEMS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Users/{userId}/Items",
    endpoint: |filter| on(filter, get_items_by_user),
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
    let restrictions = user.as_ref().map(ContentRestrictions::for_user);
    request.query.user_id = user.as_ref().map(|user| user.id);
    request.query.restrictions = restrictions;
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
    let user_root = item_list::root(state, ItemKind::UserRootFolder).await?;
    let parent = match request.parent_id {
        Some(id) => item_list::item(state, ItemId::from_uuid(id))
            .await?
            .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?,
        None if user.is_some() => match user_root.clone() {
            Some(root) => root,
            None => return Ok(Listing::Items(empty_page())),
        },
        None => match item_list::root(state, ItemKind::AggregateFolder).await? {
            Some(root) => root,
            None => return Ok(Listing::Items(empty_page())),
        },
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
        user_root.map(|root| root.id)
    };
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
            ..ItemQuery::default()
        };
        return Ok(Listing::Items(
            state.database.items().query(&libraries).await?,
        ));
    }
    let parent_id = request.parent_id.map(ItemId::from_uuid);
    query.parent = match (request.recursive, query.ids.is_empty()) {
        (true, _) => parent_id.map(ParentFilter::Descendants),
        (false, false) => parent_id.map(ParentFilter::Children),
        (false, true) => folder.map(ParentFilter::Children),
    };
    let mut page = state.database.items().query(query).await?;
    if query.sort.is_empty() && query.ids.len() > 1 {
        item_list::sort_by_request(&mut page.items, &query.ids);
    }
    Ok(Listing::Items(page))
}

/// A playlist's or collection's items (`Playlist.GetChildren`: only
/// playable ones, in playlist order unless sorted; `BoxSet.GetChildren`:
/// by premiere date unless sorted). Jellyfin re-sorts a collection by its
/// `DisplayOrder` even when the request sorts; we keep the request's.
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
            query.sort = vec![SortSpec {
                field: ItemSortField::PremiereDate,
                direction: SortDirection::Ascending,
            }];
        }
        return Ok(repository.query(query).await?);
    }
    query.is_folder = Some(false);
    if !query.sort.is_empty() {
        return Ok(repository.query(query).await?);
    }
    // Playlist order: page after ordering.
    let start = usize::try_from(std::mem::take(&mut query.start_index)).unwrap_or(usize::MAX);
    let limit = query.limit.take();
    let mut page = repository.query(query).await?;
    item_list::sort_by_request(&mut page.items, &children);
    let total = page.items.len();
    page.items.drain(..start.min(total));
    if let Some(limit) = limit {
        page.items
            .truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    if page.total_record_count.is_some() {
        page.total_record_count = Some(i64::try_from(total).unwrap_or(i64::MAX));
    }
    Ok(page)
}

/// No items (nothing scanned yet).
const fn empty_page() -> ItemPage {
    ItemPage {
        items: Vec::new(),
        total_record_count: Some(0),
    }
}
