//! `TvShowsController.GetNextUp` and `GetUpcomingEpisodes`: what to watch
//! next, and episodes about to air.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::Duration;
use chrono::Utc;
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
use foxden_library::series::next_up;
use foxden_library::series::next_up::NextUpSettings;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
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

/// The next up and upcoming routes.
pub const NEXT_UP_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Shows/NextUp",
        endpoint: |filter| routing::on(filter, get_next_up),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Shows/Upcoming",
        endpoint: |filter| routing::on(filter, get_upcoming_episodes),
    },
];

/// `GET /Shows/NextUp` (`GetNextUp`): for a series (`seriesId`), or for
/// every series the user played something of under the parent or their
/// libraries (most recently played first), the next episode.
async fn get_next_up(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested = items_request::optional_guid(&params, "userId")?;
    let id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    let user = if id.is_nil() {
        None
    } else {
        user_checks::find_user(&state, id).await?
    };
    let Some(user) = user else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let settings = NextUpSettings {
        include_resumable: params.optional_bool("enableResumable")?.unwrap_or(true),
        include_rewatching: params.optional_bool("enableRewatching")?.unwrap_or(false),
        specials_in_seasons: state.config.server().display_specials_within_seasons,
    };
    let series = next_up_series(&state, &user, &params).await?;
    let counted = params.optional_bool("enableTotalRecordCount")? != Some(false);
    let start_index = params.optional::<i32>("startIndex")?;
    let limit = params.optional::<i32>("limit")?;
    // Without a total, only as many as the page reaches.
    let wanted = limit.filter(|_| !counted).map(|limit| {
        let skip = start_index.map_or(0, |index| usize::try_from(index).unwrap_or(0));
        skip.saturating_add(usize::try_from(limit).unwrap_or(0))
    });
    let episodes =
        next_up::next_up_episodes(&state.database, &user, &series, settings, wanted).await?;
    let total = if counted { episodes.len() } else { 0 };
    let page = page(episodes, start_index, limit);
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let items = item_list::item_dtos(&state, &page, &options, Some(&user)).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: i32::try_from(total).unwrap_or(i32::MAX),
        items,
    })
}

/// The series to look at: `seriesId` when it is a series, else the
/// series played under `parentId` (or the user's libraries minus
/// `LatestItemExcludes`), since `nextUpDateCutoff`, less those the user
/// hid (ADR 0026).
async fn next_up_series(
    state: &AppState,
    user: &UserDetails,
    params: &QueryParams,
) -> Result<Vec<ItemId>, ApiError> {
    if let Some(id) = items_request::optional_guid(params, "seriesId")?.filter(|id| !id.is_nil())
        && let Some(series) = item_list::item(state, ItemId::from_uuid(id)).await?
        && series.kind == ItemKind::Series
    {
        return Ok(vec![series.id]);
    }
    let parents = match items_request::optional_guid(params, "parentId")? {
        Some(id) => item_list::parent(state, Some(user), ItemId::from_uuid(id))
            .await?
            .map(|parent| vec![parent.id])
            .unwrap_or_default(),
        None => user_libraries(state, user).await?,
    };
    if parents.is_empty() {
        return Ok(Vec::new());
    }
    let cutoff = params
        .optional::<JfDateTime>("nextUpDateCutoff")?
        .map(JfDateTime::into_datetime);
    let mut series = state
        .database
        .items()
        .recently_played_series(user.id, &parents, cutoff)
        .await?;
    // ADR 0026: series the user dropped stay out (unless asked for by id).
    if state.config.extensions().hidden_resume_items {
        let hidden = state.database.hidden_resume_items().hidden(user.id).await?;
        series.retain(|id| !hidden.iter().any(|item| item.item_id == *id));
    }
    Ok(series)
}

/// The user's libraries not excluded from "latest".
async fn user_libraries(state: &AppState, user: &UserDetails) -> Result<Vec<ItemId>, ApiError> {
    let Some(root) = item_list::root(state, ItemKind::UserRootFolder).await? else {
        return Ok(Vec::new());
    };
    let excluded: Vec<ItemId> = user
        .preference("LatestItemExcludes")
        .iter()
        .filter_map(|id| id.parse::<JfGuid>().ok())
        .map(|id| ItemId::from_uuid(id.into_uuid()))
        .collect();
    let query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent: Some(ParentFilter::Children(root.id)),
        is_folder: Some(true),
        exclude_ids: excluded,
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let libraries = state.database.items().query(&query).await?.items;
    Ok(libraries.iter().map(|library| library.id).collect())
}

/// `GET /Shows/Upcoming` (`GetUpcomingEpisodes`): episodes premiering
/// from yesterday (UTC) on, soonest first. `TotalRecordCount` is the
/// page's length, as in Jellyfin.
async fn get_upcoming_episodes(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested = items_request::optional_guid(&params, "userId")?;
    let id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    let user = if id.is_nil() {
        None
    } else {
        user_checks::find_user(&state, id).await?
    };
    let today = Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|midnight| midnight.and_utc());
    let start_index = params.optional::<i32>("startIndex")?;
    let query = ItemQuery {
        user_id: user.as_ref().map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user.as_ref())),
        parent: items_request::optional_guid(&params, "parentId")?
            .filter(|id| !id.is_nil())
            .map(|id| ParentFilter::Descendants(ItemId::from_uuid(id))),
        include_kinds: vec![ItemKind::Episode],
        min_premiere_date: today.map(|midnight| midnight - Duration::days(1)),
        sort: vec![
            SortSpec {
                field: ItemSortField::PremiereDate,
                direction: SortDirection::Ascending,
            },
            SortSpec {
                field: ItemSortField::SortName,
                direction: SortDirection::Ascending,
            },
        ],
        start_index: start_index.map_or(0, |index| u32::try_from(index).unwrap_or(0)),
        limit: params
            .optional::<i32>("limit")?
            .map(|limit| u32::try_from(limit).unwrap_or(0)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let episodes = state.database.items().query(&query).await?.items;
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let items = item_list::item_dtos(&state, &episodes, &options, user.as_ref()).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
    })
}

/// `Skip(startIndex)`, `Take(limit)`.
fn page(items: Vec<Item>, start_index: Option<i32>, limit: Option<i32>) -> Vec<Item> {
    let skip = start_index.map_or(0, |index| usize::try_from(index).unwrap_or(0));
    let take = limit.map_or(usize::MAX, |limit| usize::try_from(limit).unwrap_or(0));
    items.into_iter().skip(skip).take(take).collect()
}
