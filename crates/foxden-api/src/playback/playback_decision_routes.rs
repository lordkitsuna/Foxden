//! `/foxden/Playback/Decisions` (ADR 0019, our extension): the stored
//! playback decisions, newest first, for the dashboard.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_db::DecisionFilter;
use foxden_db::PlaybackDecision;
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
pub const PLAYBACK_DECISION_DOCS: &[FoxdenDoc] = &[FoxdenDoc {
    method: Method::GET,
    path: "/foxden/Playback/Decisions",
    summary: "Recent playback decisions and why they were made, newest first.",
    access: Access::Administrator,
    query: &[
        QueryDoc::optional("limit", QueryKind::Integer, "At most this many, 1 to 1000."),
        QueryDoc::optional("userId", QueryKind::Guid, "Only this user's."),
        QueryDoc::optional("deviceId", QueryKind::Text, "Only this device's."),
        QueryDoc::optional("itemId", QueryKind::Guid, "Only this item's."),
        QueryDoc::optional(
            "playSessionId",
            QueryKind::Text,
            "Only this play session's.",
        ),
    ],
    body: None,
    answers: &[
        AnswerDoc::json(
            200,
            "The decisions.",
            foxden_openapi::schema::<DecisionPage>,
        ),
        AnswerDoc::status(404, "The extension is switched off."),
    ],
}];

/// The decision record routes.
pub const PLAYBACK_DECISION_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/foxden/Playback/Decisions",
    endpoint: |filter| routing::on(filter, list_decisions),
}];

/// How many decisions a page holds by default, and at most.
const DEFAULT_LIMIT: i64 = 100;
const MAX_LIMIT: i64 = 1000;

/// One decision on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct DecisionDto {
    id: i64,
    play_session_id: String,
    user_id: JfGuid,
    device_id: Option<String>,
    item_id: JfGuid,
    media_source_id: String,
    play_method: String,
    transcode_reasons: Vec<String>,
    layers: Vec<String>,
    bolder: Vec<String>,
    decided_at: JfDateTime,
}

impl DecisionDto {
    fn from_decision(stored: PlaybackDecision) -> Self {
        let decision = stored.decision;
        Self {
            id: stored.id,
            play_session_id: decision.play_session_id,
            user_id: JfGuid::from_uuid(decision.user_id),
            device_id: decision.device_id,
            item_id: JfGuid::from_uuid(decision.item_id),
            media_source_id: decision.media_source_id,
            play_method: decision.play_method,
            transcode_reasons: decision.transcode_reasons,
            layers: decision.layers,
            bolder: decision.bolder,
            decided_at: JfDateTime::from(stored.decided_at),
        }
    }
}

/// A page of decisions.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct DecisionPage {
    items: Vec<DecisionDto>,
    total_record_count: usize,
}

/// `GET /foxden/Playback/Decisions?userId=&deviceId=&itemId=&playSessionId=
/// &limit=` (administrators): the newest decisions matching every given
/// filter, 100 by default, at most 1000.
async fn list_decisions(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    if !state.config.extensions().decision_records {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let limit: i64 = params.optional("limit")?.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        let message = format!("The field limit must be between 1 and {MAX_LIMIT}.");
        return Err(ApiError::Validation(vec![(
            "limit".to_owned(),
            vec![message],
        )]));
    }
    let filter = DecisionFilter {
        user_id: items_request::optional_guid(&params, "userId")?,
        device_id: params.get("deviceId").map(str::to_owned),
        item_id: items_request::optional_guid(&params, "itemId")?,
        play_session_id: params.get("playSessionId").map(str::to_owned),
    };
    let stored = state
        .database
        .playback_decisions()
        .list(&filter, limit)
        .await?;
    let items: Vec<DecisionDto> = stored.into_iter().map(DecisionDto::from_decision).collect();
    negotiation.json(&DecisionPage {
        total_record_count: items.len(),
        items,
    })
}
