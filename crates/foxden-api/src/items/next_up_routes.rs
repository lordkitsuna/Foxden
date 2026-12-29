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
use foxden_core::Library;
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
use crate::users::tracked_series_routes;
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
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let Some(user) = user else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let settings = NextUpSettings {
        include_resumable: params.optional_bool("enableResumable")?.unwrap_or(true),
        include_rewatching: params.optional_bool("enableRewatching")?.unwrap_or(false),
        specials_in_seasons: state.config.server().display_specials_within_seasons,
    };
    let mut series = next_up_series(&state, &user, &params).await?;
    let counted = params.optional_bool("enableTotalRecordCount")? != Some(false);
    let start_index = params.optional::<i32>("startIndex")?;
    let limit = params.optional::<i32>("limit")?;
    // Over every library (the home screen's row), the user's own
    // libraries give only the channels they track, at most their limit
    // (ADR 0083); their library's own row keeps all.
    let owned = if items_request::optional_guid(&params, "seriesId")?.is_none()
        && items_request::optional_guid(&params, "parentId")?.is_none()
    {
        state.database.libraries().owned_by(user.id).await?
    } else {
        Vec::new()
    };
    if !owned.is_empty() {
        let untracked = untracked_subscriptions(&state, &user, &owned, &series).await?;
        series.retain(|id| !untracked.contains(id));
    }
    // Without a total, only as many as the page reaches (all, when some
    // are left out after).
    let wanted = limit.filter(|_| !counted && owned.is_empty()).map(|limit| {
        let skip = start_index.map_or(0, |index| usize::try_from(index).unwrap_or(0));
        skip.saturating_add(usize::try_from(limit).unwrap_or(0))
    });
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let lists = options.item_lists();
    let mut episodes =
        next_up::next_up_episodes(&state.database, &user, &series, settings, wanted, lists).await?;
    if !owned.is_empty() {
        let limit = state
            .database
            .rustpiped_accounts()
            .home_next_up_limit(user.id)
            .await?
            .unwrap_or(DEFAULT_HOME_LIMIT);
        let crowding = crowding_subscriptions(&state, &owned, &episodes, limit).await?;
        episodes.retain(|episode| !crowding.contains(&episode.id));
    }
    let total = if counted { episodes.len() } else { 0 };
    let page = items_request::page(episodes, start_index, limit);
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
        && let Some(series) = series_id(state, ItemId::from_uuid(id)).await?
    {
        return Ok(vec![series]);
    }
    let parents: Vec<ItemId> = match items_request::optional_guid(params, "parentId")? {
        Some(id) => item_list::parent_id(state, Some(user), ItemId::from_uuid(id))
            .await?
            .into_iter()
            .collect(),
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

/// The home Next Up's limit for a user without a rustpiped link (whose
/// own libraries are left from one): as the link's default.
const DEFAULT_HOME_LIMIT: u32 = 2;

/// Those of `series` in the `owned` libraries that `user` does not track.
async fn untracked_subscriptions(
    state: &AppState,
    user: &UserDetails,
    owned: &[Library],
    series: &[ItemId],
) -> Result<Vec<ItemId>, ApiError> {
    let mut theirs = tracked_series_routes::in_libraries(state, owned, series).await?;
    let tracked = state
        .database
        .tracked_series()
        .tracked_of(user.id, &theirs)
        .await?;
    theirs.retain(|id| !tracked.contains(id));
    Ok(theirs)
}

/// The episodes of `owned` libraries in `episodes` (most recently played
/// series first) past the `limit` first.
async fn crowding_subscriptions(
    state: &AppState,
    owned: &[Library],
    episodes: &[Item],
    limit: u32,
) -> Result<Vec<ItemId>, ApiError> {
    let ids: Vec<ItemId> = episodes.iter().map(|episode| episode.id).collect();
    let theirs = tracked_series_routes::in_libraries(state, owned, &ids).await?;
    let mut crowding: Vec<ItemId> = ids.into_iter().filter(|id| theirs.contains(id)).collect();
    let kept = usize::try_from(limit).unwrap_or(usize::MAX);
    Ok(crowding.split_off(crowding.len().min(kept)))
}

/// `id` when it names a series: one id-only statement.
async fn series_id(state: &AppState, id: ItemId) -> Result<Option<ItemId>, ApiError> {
    let query = ItemQuery {
        ids: vec![id],
        include_kinds: vec![ItemKind::Series],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query_ids(&query).await?.pop())
}

/// The user's libraries not excluded from "latest".
async fn user_libraries(state: &AppState, user: &UserDetails) -> Result<Vec<ItemId>, ApiError> {
    let Some(root) = item_list::root_id(state, ItemKind::UserRootFolder).await? else {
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
        parent: Some(ParentFilter::Children(root)),
        is_folder: Some(true),
        exclude_ids: excluded,
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query_ids(&query).await?)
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
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let today = Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|midnight| midnight.and_utc());
    let start_index = params.optional::<i32>("startIndex")?;
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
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
        start_index: items_request::page_start(start_index),
        limit: items_request::page_limit(params.optional("limit")?),
        total_count: TotalCount::Skip,
        lists: options.item_lists(),
        ..ItemQuery::default()
    };
    let episodes = state.database.items().query_items(&query).await?;
    let items = item_list::item_dtos(&state, &episodes, &options, user.as_ref()).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
    })
}
