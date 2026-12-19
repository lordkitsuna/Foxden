//! `/foxden/Library/Unmatched` (our extension, P13.4): movies and series
//! no provider id identifies (no NFO id, none in the path), for the
//! dashboard, so the user can fix them in their media manager. The scan's
//! `ScanReport::unmatched` counts the same items.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ItemQuery;
use foxden_db::ParentFilter;
use foxden_db::PresenceFilters;
use foxden_db::TotalCount;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use schemars::JsonSchema;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::http::foxden_openapi::QueryDoc;
use crate::http::foxden_openapi::QueryKind;
use crate::items::items_request;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const UNMATCHED_REPORT_DOCS: &[FoxdenDoc] = &[FoxdenDoc {
    method: Method::GET,
    path: "/foxden/Library/Unmatched",
    summary: "Library items no metadata provider matched.",
    access: Access::Administrator,
    query: &[
        QueryDoc::optional("limit", QueryKind::Integer, "At most this many."),
        QueryDoc::optional("startIndex", QueryKind::Integer, "Skip this many."),
        QueryDoc::optional("parentId", QueryKind::Guid, "Only below this folder."),
    ],
    body: None,
    answers: &[
        AnswerDoc::json(200, "The items.", foxden_openapi::schema::<UnmatchedPage>),
        AnswerDoc::status(404, "The extension is switched off."),
    ],
}];

/// The unmatched report routes.
pub const UNMATCHED_REPORT_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/foxden/Library/Unmatched",
    endpoint: |filter| routing::on(filter, unmatched_items),
}];

/// How many items a page holds by default, and at most.
const DEFAULT_LIMIT: u32 = 100;
const MAX_LIMIT: u32 = 1000;

/// One unmatched item on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct UnmatchedItem {
    id: JfGuid,
    name: String,
    /// `Movie` or `Series`.
    r#type: String,
    path: Option<String>,
    production_year: Option<i32>,
    /// The library (`CollectionFolder`) it is in.
    library_id: Option<JfGuid>,
    date_created: JfDateTime,
}

impl UnmatchedItem {
    fn from_item(item: &Item) -> Self {
        let guid = |id: ItemId| JfGuid::from(id.as_uuid());
        Self {
            id: guid(item.id),
            name: item.names.name.clone(),
            r#type: item.kind.as_str().to_owned(),
            path: item.path.clone(),
            production_year: item.dates.production_year,
            library_id: item.links.top_parent_id.map(guid),
            date_created: JfDateTime::from(item.dates.date_created),
        }
    }
}

/// A page of unmatched items.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct UnmatchedPage {
    items: Vec<UnmatchedItem>,
    total_record_count: i64,
    start_index: u32,
}

/// `GET /foxden/Library/Unmatched?parentId=&startIndex=&limit=`
/// (administrators): by sort name, 100 by default, at most 1000;
/// `parentId` limits it to the items below a library or folder.
async fn unmatched_items(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    if !state.config.extensions().unmatched_report {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let limit: u32 = params.optional("limit")?.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        let message = format!("The field limit must be between 1 and {MAX_LIMIT}.");
        return Err(ApiError::Validation(vec![(
            "limit".to_owned(),
            vec![message],
        )]));
    }
    let start_index: u32 = params.optional("startIndex")?.unwrap_or(0);
    let parent = items_request::optional_guid(&params, "parentId")?
        .map(|id| ParentFilter::Descendants(ItemId::from_uuid(id)));
    let query = ItemQuery {
        parent,
        include_kinds: vec![ItemKind::Movie, ItemKind::Series],
        is_virtual: Some(false),
        presence: PresenceFilters {
            has_any_provider_id: Some(false),
            ..PresenceFilters::default()
        },
        start_index,
        limit: Some(limit),
        total_count: TotalCount::Include,
        ..ItemQuery::default()
    };
    let page = state.database.items().query(&query).await?;
    let items = page.items.iter().map(UnmatchedItem::from_item).collect();
    negotiation.json(&UnmatchedPage {
        items,
        total_record_count: page.total_record_count.unwrap_or(0),
        start_index,
    })
}
