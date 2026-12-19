//! `/foxden/Playback/LearnedLimits` (ADR 0019 safe retry, our extension):
//! what devices learned from failed bolder decisions, and resetting it.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_db::LearnedLimit;
use foxden_model::JfDateTime;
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

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const LEARNED_LIMIT_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Playback/LearnedLimits",
        summary: "What devices were found unable to play (learned from their failures).",
        access: Access::Administrator,
        query: &[QueryDoc::optional(
            "deviceId",
            QueryKind::Text,
            "Only this device's limits.",
        )],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The limits.", foxden_openapi::schema::<LimitPage>),
            AnswerDoc::status(404, "The extension is switched off."),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/Playback/LearnedLimits",
        summary: "Forgets a device's learned limits.",
        access: Access::Administrator,
        query: &[
            QueryDoc::required("deviceId", QueryKind::Text, "The device."),
            QueryDoc::optional("layer", QueryKind::Text, "Only this layer."),
            QueryDoc::optional(
                "characteristic",
                QueryKind::Text,
                "Only this characteristic.",
            ),
        ],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Forgotten."),
            AnswerDoc::status(404, "The extension is switched off."),
        ],
    },
];

/// The learned limit routes.
pub const LEARNED_LIMIT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Playback/LearnedLimits",
        endpoint: |filter| routing::on(filter, list_limits),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/Playback/LearnedLimits",
        endpoint: |filter| routing::on(filter, reset_limits),
    },
];

/// One learned limit on the wire.
#[derive(Debug, Serialize, JsonSchema)]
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
#[derive(Debug, Serialize, JsonSchema)]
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

/// `GET /foxden/Playback/LearnedLimits?deviceId=` (administrators): what the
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

/// `DELETE /foxden/Playback/LearnedLimits?deviceId=&layer=&characteristic=`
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
