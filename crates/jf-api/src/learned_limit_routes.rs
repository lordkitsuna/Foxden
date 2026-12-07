//! `/rs/Playback/LearnedLimits` (ADR 0019 safe retry, our extension):
//! what devices learned from failed bolder decisions, and resetting it.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use jf_db::LearnedLimit;
use jf_model::JfDateTime;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;

/// The learned limit routes.
pub const LEARNED_LIMIT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/rs/Playback/LearnedLimits",
        endpoint: |filter| routing::on(filter, list_limits),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/rs/Playback/LearnedLimits",
        endpoint: |filter| routing::on(filter, reset_limits),
    },
];

/// One learned limit on the wire.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct LearnedLimitDto {
    device_id: String,
    layer: String,
    characteristic: String,
    play_session_id: String,
    learned_at: JfDateTime,
}

impl LearnedLimitDto {
    fn from_limit(limit: LearnedLimit) -> Self {
        Self {
            device_id: limit.device_id,
            layer: limit.layer,
            characteristic: limit.characteristic,
            play_session_id: limit.play_session_id,
            learned_at: JfDateTime::from(limit.learned_at),
        }
    }
}

/// A list of learned limits.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct LimitPage {
    items: Vec<LearnedLimitDto>,
    total_record_count: usize,
}

/// 404 when the safe retry is switched off.
fn enabled(state: &AppState) -> Result<(), ApiError> {
    if state.config.extensions().safe_retry {
        Ok(())
    } else {
        Err(ApiError::Status(StatusCode::NOT_FOUND))
    }
}

/// `GET /rs/Playback/LearnedLimits?deviceId=` (administrators): what the
/// device (or every device) learned, newest first.
async fn list_limits(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    let limits = state
        .database
        .learned_limits()
        .list(params.get("deviceId"))
        .await?;
    let items: Vec<LearnedLimitDto> = limits
        .into_iter()
        .map(LearnedLimitDto::from_limit)
        .collect();
    negotiation.json(&LimitPage {
        total_record_count: items.len(),
        items,
    })
}

/// `DELETE /rs/Playback/LearnedLimits?deviceId=&layer=&characteristic=`
/// (administrators): forgets what the device learned, all of it or only
/// for a layer (and characteristic). 204.
async fn reset_limits(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    let device_id = params.required("deviceId")?;
    let layer = params.get("layer");
    let characteristic = params.get("characteristic");
    state
        .database
        .learned_limits()
        .reset(device_id, layer, characteristic)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
