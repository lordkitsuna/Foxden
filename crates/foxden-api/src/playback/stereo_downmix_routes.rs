//! `/foxden/Playback/StereoDownmix` (ADR 0011, our extension): the caller's
//! choice, per device, to have audio mixed to stereo on the server.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_auth::AuthorizationInfo;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::http::foxden_openapi::QueryDoc;
use crate::http::foxden_openapi::QueryKind;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const STEREO_DOWNMIX_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Playback/StereoDownmix",
        summary: "Whether the signed-in user's device gets stereo downmixes.",
        access: Access::User,
        query: &[QueryDoc::optional(
            "deviceId",
            QueryKind::Text,
            "The device; the caller's own when left out.",
        )],
        body: None,
        answers: &[
            AnswerDoc::json(
                200,
                "The setting.",
                foxden_openapi::schema::<StereoDownmixSetting>,
            ),
            AnswerDoc::status(403, "No user is signed in."),
            AnswerDoc::status(404, "The extension is switched off."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Playback/StereoDownmix",
        summary: "Sets whether the signed-in user's device gets stereo downmixes.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(
            foxden_openapi::schema::<StereoDownmixSetting>,
        )),
        answers: &[
            AnswerDoc::status(204, "Saved."),
            AnswerDoc::status(403, "No user is signed in."),
            AnswerDoc::status(404, "The extension is switched off."),
        ],
    },
];

/// The stereo downmix routes.
pub const STEREO_DOWNMIX_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Playback/StereoDownmix",
        endpoint: |filter| routing::on(filter, get_setting),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Playback/StereoDownmix",
        endpoint: |filter| routing::on(filter, set_setting),
    },
];

/// The preference on one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
pub struct StereoDownmixSetting {
    /// The device; when set, absent means the caller's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub enabled: bool,
}

/// `GET /foxden/Playback/StereoDownmix?deviceId=`: whether the caller wants
/// stereo from the server on the device (the calling one by default).
async fn get_setting(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    params: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let (user_id, device_id) = target(&state, info, params.get("deviceId"))?;
    let enabled = state
        .database
        .stereo_downmix()
        .is_enabled(user_id, &device_id)
        .await?;
    negotiation.json(&StereoDownmixSetting {
        device_id: Some(device_id),
        enabled,
    })
}

/// `POST /foxden/Playback/StereoDownmix` with `{"DeviceId": ..., "Enabled":
/// true}`: turns the preference on or off (204).
async fn set_setting(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    body: Result<JsonBody<StereoDownmixSetting>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(setting) = body.map_err(|rejection| rejection.for_parameter("setting"))?;
    let info = &authorized.auth.info;
    let (user_id, device_id) = target(&state, info, setting.device_id.as_deref())?;
    state
        .database
        .stereo_downmix()
        .set(user_id, &device_id, setting.enabled)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The caller's user and the named or calling device.
///
/// # Errors
/// The extension is off (404), the caller has no user (an API key, 403)
/// or no device is known (400).
fn target(
    state: &AppState,
    info: &AuthorizationInfo,
    device_id: Option<&str>,
) -> Result<(Uuid, String), ApiError> {
    if !state.config.extensions().stereo_downmix {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let user_id = info
        .user_id
        .ok_or(ApiError::Status(StatusCode::FORBIDDEN))?;
    let named = device_id.filter(|id| !id.trim().is_empty());
    let device_id = named.or(info.device_id.as_deref()).ok_or_else(|| {
        let message = "The deviceId field is required.".to_owned();
        ApiError::Validation(vec![("deviceId".to_owned(), vec![message])])
    })?;
    Ok((user_id, device_id.to_owned()))
}
