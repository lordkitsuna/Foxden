//! `SuggestionsController`: random items to suggest.

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::MediaType;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDtoQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

/// The suggestions route.
pub const SUGGESTIONS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Items/Suggestions",
    endpoint: |filter| routing::on(filter, get_suggestions),
}];

/// `GET /Users/{userId}/Suggestions`: obsolete, left out of the spec,
/// still served.
pub const HIDDEN_SUGGESTIONS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Users/{userId}/Suggestions",
    endpoint: |filter| routing::on(filter, get_suggestions),
}];

/// `GET /Items/Suggestions` (`GetSuggestions`): random, non-virtual items
/// of the `type`s and `mediaType`s asked for, with every field, for
/// `userId` (query or route) or the caller. Jellyfin ignores the caller
/// when no `userId` is sent, so a restricted user would see everything;
/// we apply their restrictions (ADR 0012). No total unless
/// `enableTotalRecordCount=true` (then the page's length stands in).
async fn get_suggestions(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let id = user_checks::request_user_id(&authorized.auth.info, target.user_id)?;
    let user = if id.is_nil() {
        None
    } else {
        user_checks::find_user(&state, id).await?
    };
    let kinds: Vec<BaseItemKind> = params.comma_list("type");
    let start_index = params.optional::<i32>("startIndex")?;
    let query = ItemQuery {
        user_id: user.as_ref().map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user.as_ref())),
        include_kinds: items_request::kinds(&kinds),
        media_types: params
            .comma_list::<String>("mediaType")
            .iter()
            .filter_map(|name| items_request::named(MediaType::ALL, name, |kind| kind.as_str()))
            .collect(),
        is_virtual: Some(false),
        sort: vec![SortSpec {
            field: ItemSortField::Random,
            direction: SortDirection::Descending,
        }],
        start_index: start_index.map_or(0, |index| u32::try_from(index).unwrap_or(0)),
        limit: params
            .optional::<i32>("limit")?
            .map(|limit| u32::try_from(limit).unwrap_or(0)),
        total_count: if params.optional_bool("enableTotalRecordCount")? == Some(true) {
            TotalCount::Include
        } else {
            TotalCount::Skip
        },
        ..ItemQuery::default()
    };
    let page = state.database.items().query(&query).await?;
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    let items = item_list::item_dtos(&state, &page.items, &options, user.as_ref()).await?;
    let total = page
        .total_record_count
        .and_then(|total| i32::try_from(total).ok())
        .unwrap_or_else(|| i32::try_from(items.len()).unwrap_or(i32::MAX));
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: total,
        items,
    })
}
