//! `YearsController`: the production years of the items under a folder,
//! as `Year` items, and one year.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ParentFilter;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::SortOrder;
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

/// The year routes.
pub const YEARS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Years",
        endpoint: |filter| routing::on(filter, get_years),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Years/{year}",
        endpoint: |filter| routing::on(filter, get_year),
    },
];

/// `GET /Years` (`GetYears`): the years of the items under `parentId`
/// (else the user's root folder, or the root for an API key), all the
/// way down unless `recursive=false`, of the kinds and media types asked
/// for; ascending, or descending with `sortOrder=Descending`.
async fn get_years(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = request_user(&state, &authorized, &params).await?;
    let include: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
    let mut query = ItemQuery {
        user_id: user.as_ref().map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user.as_ref())),
        include_kinds: items_request::kinds(&include),
        exclude_kinds: items_request::kinds(&params.comma_list("excludeItemTypes")),
        media_types: params
            .comma_list::<String>("mediaTypes")
            .iter()
            .filter_map(|name| items_request::named(MediaType::ALL, name, |kind| kind.as_str()))
            .collect(),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let parent = match items_request::optional_guid(&params, "parentId")? {
        Some(id) => item_list::parent(&state, user.as_ref(), ItemId::from_uuid(id)).await?,
        None if user.is_some() => item_list::root(&state, ItemKind::UserRootFolder).await?,
        None => item_list::root(&state, ItemKind::AggregateFolder).await?,
    };
    let mut years = match parent {
        Some(parent) if parent.is_folder => {
            let recursive = params.optional_bool("recursive")?.unwrap_or(true);
            query.parent = Some(if recursive {
                ParentFilter::Descendants(parent.id)
            } else {
                ParentFilter::Children(parent.id)
            });
            state.database.items().production_years(&query).await?
        }
        Some(parent) => {
            query.ids = vec![parent.id];
            state.database.items().production_years(&query).await?
        }
        None => Vec::new(),
    };
    let order: Vec<SortOrder> = params.comma_list("sortOrder");
    if order.first() == Some(&SortOrder::Descending) {
        years.reverse();
    }
    let total = years.len();
    let start_index = params.optional::<i32>("startIndex")?;
    let skip = start_index.map_or(0, |index| usize::try_from(index).unwrap_or(0));
    let take = params
        .optional::<i32>("limit")?
        .map_or(usize::MAX, |limit| usize::try_from(limit).unwrap_or(0));
    let page: Vec<i32> = years.into_iter().skip(skip).take(take).collect();
    let items = year_items(&state, &page).await?;
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let dtos = item_list::item_dtos(&state, &items, &options, user.as_ref()).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: i32::try_from(total).unwrap_or(i32::MAX),
        items: dtos,
    })
}

/// `GET /Years/{year}` (`GetYear`): the year's item with every field; 0
/// or below is 400 (`ArgumentOutOfRangeException`), a number that does
/// not parse a binding 400.
async fn get_year(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(year): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let Ok(year) = year.parse::<i32>() else {
        return Err(ApiError::from(crate::QueryError {
            name: "year".to_owned(),
            value: year,
        }));
    };
    if year <= 0 {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let user = request_user(&state, &authorized, &params).await?;
    let items = year_items(&state, &[year]).await?;
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    let mut dtos = item_list::item_dtos(&state, &items, &options, user.as_ref()).await?;
    negotiation.json(&dtos.pop())
}

/// The `Year` items for `years`, in order: stored ones, else what
/// `GetYear` would create (unsaved).
async fn year_items(state: &AppState, years: &[i32]) -> Result<Vec<Item>, ApiError> {
    let data_dir = state.environment.paths.data_dir.clone();
    let case = if state.config.server().enable_normalized_item_by_name_ids {
        PathCase::Insensitive
    } else {
        PathCase::Sensitive
    };
    let ids: Vec<ItemId> = years
        .iter()
        .map(|year| foxden_core::year_id(*year, &data_dir, case))
        .collect();
    let stored = state.database.items().get_many(&ids).await?;
    let mut items = Vec::with_capacity(years.len());
    for (year, id) in years.iter().zip(ids) {
        let item = match stored.iter().find(|item| item.id == id) {
            Some(item) => item.clone(),
            None => {
                let name = year.to_string();
                let mut item = Item::new(id, ItemKind::Year, &name);
                item.path = foxden_core::by_name_path(ItemKind::Year, &name, &data_dir)
                    .map(|path| path.to_string_lossy().into_owned());
                item.dates.production_year = Some(*year);
                item
            }
        };
        items.push(item);
    }
    Ok(items)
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
