//! `/rs/Playback/DeviceOverrides` (ADR 0019 item 8, our extension): an
//! administrator's settings for devices over their profiles.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use schemars::JsonSchema;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::device_override::DeviceOverride;
use crate::rs_openapi;
use crate::rs_openapi::Access;
use crate::rs_openapi::AnswerDoc;
use crate::rs_openapi::BodyDoc;
use crate::rs_openapi::QueryDoc;
use crate::rs_openapi::QueryKind;
use crate::rs_openapi::RsDoc;

/// The descriptions of these routes (`docs/rs-openapi.json`).
pub const DEVICE_OVERRIDE_DOCS: &[RsDoc] = &[
    RsDoc {
        method: Method::GET,
        path: "/rs/Playback/DeviceOverrides",
        summary: "The playback overrides set for devices.",
        access: Access::Administrator,
        query: &[QueryDoc::optional(
            "deviceId",
            QueryKind::Text,
            "Only this device's override.",
        )],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The overrides.", rs_openapi::schema::<OverridePage>),
            AnswerDoc::status(404, "The extension is switched off."),
        ],
    },
    RsDoc {
        method: Method::POST,
        path: "/rs/Playback/DeviceOverrides",
        summary: "Sets a device's playback override.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(rs_openapi::schema::<DeviceOverride>)),
        answers: &[
            AnswerDoc::status(204, "Saved."),
            AnswerDoc::status(404, "The extension is switched off."),
        ],
    },
    RsDoc {
        method: Method::DELETE,
        path: "/rs/Playback/DeviceOverrides",
        summary: "Removes a device's playback override.",
        access: Access::Administrator,
        query: &[QueryDoc::required(
            "deviceId",
            QueryKind::Text,
            "The device.",
        )],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Removed."),
            AnswerDoc::status(404, "The extension is switched off."),
        ],
    },
];

/// The device override routes.
pub const DEVICE_OVERRIDE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/rs/Playback/DeviceOverrides",
        endpoint: |filter| routing::on(filter, list_overrides),
    },
    ApiRoute {
        method: Method::POST,
        path: "/rs/Playback/DeviceOverrides",
        endpoint: |filter| routing::on(filter, set_override),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/rs/Playback/DeviceOverrides",
        endpoint: |filter| routing::on(filter, delete_override),
    },
];

/// A list of device settings.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct OverridePage {
    items: Vec<DeviceOverride>,
    total_record_count: usize,
}

/// 404 when the extension is switched off.
fn enabled(state: &AppState) -> Result<(), ApiError> {
    if state.config.extensions().device_overrides {
        Ok(())
    } else {
        Err(ApiError::Status(StatusCode::NOT_FOUND))
    }
}

/// `GET /rs/Playback/DeviceOverrides?deviceId=` (administrators): every
/// device's settings, or only the named device's.
async fn list_overrides(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    let wanted = params.get("deviceId");
    let mut items = Vec::new();
    for stored in state.database.device_overrides().list().await? {
        if wanted.is_some_and(|device| device != stored.device_id) {
            continue;
        }
        let mut settings: DeviceOverride =
            serde_json::from_value(stored.settings).unwrap_or_default();
        settings.device_id = Some(stored.device_id);
        items.push(settings);
    }
    negotiation.json(&OverridePage {
        total_record_count: items.len(),
        items,
    })
}

/// `POST /rs/Playback/DeviceOverrides` with the settings and their
/// `DeviceId` (administrators): replaces the device's settings. 204.
async fn set_override(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<DeviceOverride>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    let JsonBody(mut settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    let device_id = settings
        .device_id
        .take()
        .filter(|device| !device.trim().is_empty());
    let mut problems = settings.problems();
    if device_id.is_none() {
        problems.insert(0, "The DeviceId field is required.".to_owned());
    }
    let Some(device_id) = device_id.filter(|_| problems.is_empty()) else {
        return Err(ApiError::Validation(vec![(
            "settings".to_owned(),
            problems,
        )]));
    };
    let value =
        serde_json::to_value(&settings).map_err(|error| ApiError::Internal(error.to_string()))?;
    state
        .database
        .device_overrides()
        .set(&device_id, &value)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /rs/Playback/DeviceOverrides?deviceId=` (administrators): 204,
/// or 404 when the device has no settings.
async fn delete_override(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    enabled(&state)?;
    let device_id = params.required("deviceId")?;
    if state.database.device_overrides().delete(device_id).await? {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(ApiError::Status(StatusCode::NOT_FOUND))
    }
}
