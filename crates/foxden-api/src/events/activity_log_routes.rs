//! `ActivityLogController` (administrators): `GET
//! /System/ActivityLog/Entries?startIndex=&limit=&minDate=&hasUserId=`,
//! newest first, 100 by default.

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_db::ActivityQuery;
use foxden_model::JfDateTime;
use foxden_model::generated::objects::ActivityLogEntryQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::events::activity_log;

/// The activity log routes.
pub const ACTIVITY_LOG_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/System/ActivityLog/Entries",
    endpoint: |filter| routing::on(filter, get_log_entries),
}];

/// `GetLogEntries`.
async fn get_log_entries(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let start_index: Option<i32> = params.optional("startIndex")?;
    let limit: Option<i32> = params.optional("limit")?;
    let query = ActivityQuery {
        start_index: i64::from(start_index.unwrap_or(0).max(0)),
        limit: i64::from(limit.unwrap_or(100).max(0)),
        min_date: params
            .optional::<JfDateTime>("minDate")?
            .map(JfDateTime::into_datetime),
        has_user_id: params.optional_bool("hasUserId")?,
    };
    let page = state.database.activity_log().page(query).await?;
    negotiation.json(&ActivityLogEntryQueryResult {
        items: page
            .entries
            .into_iter()
            .map(activity_log::entry_dto)
            .collect(),
        start_index: start_index.unwrap_or(0),
        total_record_count: i32::try_from(page.total).unwrap_or(i32::MAX),
    })
}
