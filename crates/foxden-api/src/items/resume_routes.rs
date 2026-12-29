//! `ItemsController`'s resume list (`GetResumeItems`): items a user has
//! started and not finished, most recently played first.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use uuid::Uuid;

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

/// The resume list route.
pub const RESUME_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/UserItems/Resume",
    endpoint: |filter| routing::on(filter, get_resume_items),
}];

/// `GET /Users/{userId}/Items/Resume`: obsolete, left out of the spec,
/// still served.
pub const HIDDEN_RESUME_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Users/{userId}/Items/Resume",
    endpoint: |filter| routing::on(filter, get_resume_items_by_user),
}];

/// `GET /UserItems/Resume` (`[Authorize]`).
async fn get_resume_items(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user_id = items_request::optional_guid(&params, "userId")?;
    resume_items(&state, &authorized, &negotiation, &params, user_id).await
}

/// `GET /Users/{userId}/Items/Resume` (obsolete).
async fn get_resume_items_by_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    resume_items(&state, &authorized, &negotiation, &params, Some(user_id)).await
}

/// The action after binding the user.
async fn resume_items(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    negotiation: &Negotiation,
    params: &QueryParams,
    requested: Option<Uuid>,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let user_id = user_checks::request_user_id(info, requested)?;
    let user = if user_id.is_nil() {
        None
    } else {
        user_checks::find_user(state, user_id).await?
    };
    let Some(user) = user else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let options = DtoOptions::from_query(params, info.client.as_deref())?;
    let start_index = params.optional::<i32>("startIndex")?;
    let mut query = resume_query(params, &user)?;
    query.lists = options.item_lists();
    if let Some(ParentFilter::Descendants(id)) = query.parent {
        let id = item_list::ancestor_id(state, Some(&user), Some(id)).await?;
        query.parent = id.map(ParentFilter::Descendants);
    }
    // ADR 0026: what the user dropped stays out.
    if state.config.extensions().hidden_resume_items {
        query.hidden_by = Some(user.id);
    }
    query.start_index = items_request::page_start(start_index);
    if query.parent.is_none() {
        query.ancestor_ids = included_libraries(state, &user).await?;
    }
    if params.optional_bool("excludeActiveSessions")? == Some(true) {
        query.exclude_ids = playing_items(state, user.id);
    }
    if query.parent.is_none() {
        let crowding = crowding_subscriptions(state, &user, &query).await?;
        query.exclude_ids.extend(crowding);
    }
    let page = state.database.items().query(&query).await?;
    let total = page.total_record_count;
    let items = item_list::item_dtos(state, &page.items, &options, Some(&user)).await?;
    let result = BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: total
            .and_then(|total| i32::try_from(total).ok())
            .unwrap_or_else(|| i32::try_from(items.len()).unwrap_or(i32::MAX)),
        items,
    };
    negotiation.json(&result)
}

/// The query the action runs: started, not virtual, under the parent (or
/// anywhere the user may look), most recently played first.
fn resume_query(params: &QueryParams, user: &UserDetails) -> Result<ItemQuery, ApiError> {
    let include: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
    let exclude: Vec<BaseItemKind> = params.comma_list("excludeItemTypes");
    let parent = items_request::optional_guid(params, "parentId")?
        .filter(|id| !id.is_nil())
        .map(|id| ParentFilter::Descendants(ItemId::from_uuid(id)));
    Ok(ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent,
        include_kinds: items_request::kinds(&include),
        exclude_kinds: items_request::kinds(&exclude),
        media_types: params
            .comma_list::<String>("mediaTypes")
            .iter()
            .filter_map(|name| items_request::named(MediaType::ALL, name, |kind| kind.as_str()))
            .collect(),
        is_virtual: Some(false),
        is_resumable: Some(true),
        search_term: params.get("searchTerm").map(str::to_owned),
        sort: vec![SortSpec {
            field: ItemSortField::DatePlayed,
            direction: SortDirection::Descending,
        }],
        limit: items_request::page_limit(params.optional("limit")?),
        total_count: match params.optional_bool("enableTotalRecordCount")? {
            Some(false) => TotalCount::Skip,
            _ => TotalCount::Include,
        },
        ..ItemQuery::default()
    })
}

/// The user's libraries minus those excluded from "latest"
/// (`LatestItemExcludes`), which the resume list skips too. None left, or
/// none excluded, means no limit (Jellyfin's empty `AncestorIds`).
async fn included_libraries(state: &AppState, user: &UserDetails) -> Result<Vec<ItemId>, ApiError> {
    let excluded: Vec<ItemId> = user
        .preference("LatestItemExcludes")
        .iter()
        .filter_map(|id| id.parse::<JfGuid>().ok())
        .map(|id| ItemId::from_uuid(id.into_uuid()))
        .collect();
    if excluded.is_empty() {
        return Ok(Vec::new());
    }
    let Some(root) = item_list::root_id(state, ItemKind::UserRootFolder).await? else {
        return Ok(Vec::new());
    };
    let libraries = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent: Some(ParentFilter::Children(root)),
        is_folder: Some(true),
        exclude_ids: excluded,
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query_ids(&libraries).await?)
}

/// The most videos of the user's own libraries (their rustpiped
/// subscriptions) in a resume or next up list over every library, as on
/// the home screen: a feed leaves many videos half watched, and each of
/// its channels is a series with a next video, which would push out
/// everything else. A library's own list (`parentId`) keeps them all.
pub(crate) const SUBSCRIPTION_HOME_LIMIT: usize = 2;

/// The resumable videos of the user's own libraries past the
/// `SUBSCRIPTION_HOME_LIMIT` most recently played: those `query` (a
/// list over every library) leaves out.
async fn crowding_subscriptions(
    state: &AppState,
    user: &UserDetails,
    query: &ItemQuery,
) -> Result<Vec<ItemId>, ApiError> {
    let owned = state.database.libraries().owned_by(user.id).await?;
    if owned.is_empty() {
        return Ok(Vec::new());
    }
    let subscriptions = ItemQuery {
        ancestor_ids: owned.iter().map(|library| library.id).collect(),
        start_index: 0,
        limit: None,
        total_count: TotalCount::Skip,
        ..query.clone()
    };
    let mut ids = state.database.items().query_ids(&subscriptions).await?;
    Ok(ids.split_off(ids.len().min(SUBSCRIPTION_HOME_LIMIT)))
}

/// What the user's sessions are playing (`excludeActiveSessions`).
fn playing_items(state: &AppState, user: Uuid) -> Vec<ItemId> {
    let mut playing = Vec::new();
    for session in state.sessions.all() {
        if session.user_id.into_uuid() != user {
            continue;
        }
        if let Some(item) = session.now_playing_item {
            playing.push(ItemId::from_uuid(item.id.into_uuid()));
        }
    }
    playing
}
