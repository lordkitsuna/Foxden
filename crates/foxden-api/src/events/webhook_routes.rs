//! `/foxden/Webhooks` (ADR 0061, our extension): the outgoing webhooks,
//! for administrators. A webhook is a name, an `http`/`https` URL, the
//! secret deliveries are signed with (made when none is given; shown
//! only in the answer that set it), the event types it wants (all when
//! empty) and whether it is enabled.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_db::Webhook;
use foxden_db::WebhookSettings;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use reqwest::Url;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::events::server_event::ServerEvent;
use crate::events::webhook_delivery::DeliveryResult;
use crate::events::webhook_delivery::Posting;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::users::user_checks;

/// The longest name.
const MAX_NAME: usize = 200;
/// The longest URL.
const MAX_URL: usize = 2048;
/// The shortest and longest secret.
const SECRET_LENGTHS: std::ops::RangeInclusive<usize> = 16..=512;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const WEBHOOK_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Webhooks",
        summary: "The webhooks.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The webhooks (without their secrets).",
            foxden_openapi::schema::<Vec<WebhookDto>>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Webhooks",
        summary: "Adds a webhook.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<WebhookBody>)),
        answers: &[AnswerDoc::json(
            200,
            "The webhook, its secret shown once.",
            foxden_openapi::schema::<WebhookDto>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Webhooks/{webhookId}",
        summary: "Changes a webhook.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<WebhookBody>)),
        answers: &[
            AnswerDoc::json(200, "The webhook.", foxden_openapi::schema::<WebhookDto>),
            AnswerDoc::status(404, "No such webhook."),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/Webhooks/{webhookId}",
        summary: "Removes a webhook.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Removed."),
            AnswerDoc::status(404, "No such webhook."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Webhooks/{webhookId}/Test",
        summary: "Sends a test event to a webhook.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(
                200,
                "How the delivery went.",
                foxden_openapi::schema::<TestResult>,
            ),
            AnswerDoc::status(404, "No such webhook."),
        ],
    },
];

/// The webhook routes.
pub const WEBHOOK_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Webhooks",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Webhooks",
        endpoint: |filter| routing::on(filter, create),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Webhooks/{webhookId}",
        endpoint: |filter| routing::on(filter, update),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/Webhooks/{webhookId}",
        endpoint: |filter| routing::on(filter, delete),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Webhooks/{webhookId}/Test",
        endpoint: |filter| routing::on(filter, test),
    },
];

/// A webhook on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct WebhookDto {
    id: JfGuid,
    name: String,
    url: String,
    /// Only in the answer that set it.
    #[serde(skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
    event_types: Vec<String>,
    enabled: bool,
    created_at: JfDateTime,
}

impl WebhookDto {
    /// `webhook` on the wire, its secret shown when `show_secret`.
    fn from_webhook(webhook: Webhook, show_secret: bool) -> Self {
        Self {
            id: JfGuid::from(webhook.id),
            name: webhook.name,
            url: webhook.url,
            secret: show_secret.then_some(webhook.secret),
            event_types: webhook.event_types,
            enabled: webhook.enabled,
            created_at: JfDateTime::from(webhook.created_at),
        }
    }
}

/// A webhook as posted; in an update, an absent field is kept.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct WebhookBody {
    name: Option<String>,
    url: Option<String>,
    /// Made, for a new webhook, when absent.
    secret: Option<String>,
    /// Empty for every type.
    event_types: Option<Vec<String>>,
    /// True for a new webhook when absent.
    enabled: Option<bool>,
}

impl WebhookBody {
    /// This body with `stored`'s values where it has none.
    fn or_stored(self, stored: Webhook) -> Self {
        Self {
            name: self.name.or(Some(stored.name)),
            url: self.url.or(Some(stored.url)),
            secret: self.secret.or(Some(stored.secret)),
            event_types: self.event_types.or(Some(stored.event_types)),
            enabled: self.enabled.or(Some(stored.enabled)),
        }
    }
}

/// A test delivery's outcome.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct TestResult {
    /// The receiver's answer.
    status_code: Option<u16>,
    /// Why there was no answer.
    error: Option<String>,
}

/// `GET /foxden/Webhooks`: every webhook, oldest first.
async fn list(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let webhooks = state.database.webhooks().list().await?;
    let mut dtos = Vec::new();
    for webhook in webhooks {
        dtos.push(WebhookDto::from_webhook(webhook, false));
    }
    Ok(Json(dtos).into_response())
}

/// `POST /foxden/Webhooks`: a new webhook, answered as stored.
async fn create(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<WebhookBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("webhook"))?;
    let settings = checked(body)?;
    let webhook = state.database.webhooks().create(&settings).await?;
    reload(&state).await;
    Ok(Json(WebhookDto::from_webhook(webhook, true)).into_response())
}

/// `POST /foxden/Webhooks/{webhookId}`: changes the settings given.
async fn update(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(webhook_id): Path<String>,
    body: Result<JsonBody<WebhookBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("webhookId", &webhook_id)?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("webhook"))?;
    let webhooks = state.database.webhooks();
    let Some(stored) = webhooks.get(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let new_secret = body.secret.is_some();
    let settings = checked(body.or_stored(stored))?;
    let Some(webhook) = webhooks.update(id, &settings).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    reload(&state).await;
    Ok(Json(WebhookDto::from_webhook(webhook, new_secret)).into_response())
}

/// `DELETE /foxden/Webhooks/{webhookId}`; 204.
async fn delete(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(webhook_id): Path<String>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("webhookId", &webhook_id)?;
    if !state.database.webhooks().delete(id).await? {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    reload(&state).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /foxden/Webhooks/{webhookId}/Test`: posts a `Test` event once (even
/// to a disabled webhook) and answers how it went.
async fn test(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(webhook_id): Path<String>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("webhookId", &webhook_id)?;
    let Some(webhook) = state.database.webhooks().get(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let body = json!({
        "Sequence": 0,
        "Date": Utc::now(),
        "Type": "Test",
        "Data": {},
    });
    let body = body.to_string();
    let posting = Posting {
        type_name: "Test",
        delivery_id: "test",
        body: body.as_bytes(),
    };
    let result = state.webhooks.post(&webhook, posting).await;
    let answer = match result {
        DeliveryResult::Answered(status) => TestResult {
            status_code: Some(status),
            error: None,
        },
        DeliveryResult::Failed(error) => TestResult {
            status_code: None,
            error: Some(error),
        },
    };
    Ok(Json(answer).into_response())
}

/// Applies a stored change to the deliveries; a failure is logged (the
/// change is saved, and the next reload applies it).
async fn reload(state: &AppState) {
    if let Err(error) = state.webhooks.reload(&state.database).await {
        tracing::error!(%error, "cannot apply the webhook change yet");
    }
}

/// The settings `body` asks for, or a 400 naming what is wrong.
fn checked(body: WebhookBody) -> Result<WebhookSettings, ApiError> {
    let mut problems = Vec::new();
    let name = body.name.unwrap_or_default().trim().to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        problems.push(format!(
            "The Name field must hold 1 to {MAX_NAME} characters."
        ));
    }
    let url = body.url.unwrap_or_default().trim().to_owned();
    let is_web_url = url.len() <= MAX_URL
        && Url::parse(&url)
            .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.has_host());
    if !is_web_url {
        problems.push("The Url field must be an http or https URL.".to_owned());
    }
    let mut event_types = Vec::new();
    for requested in body.event_types.iter().flatten() {
        match ServerEvent::TYPES
            .iter()
            .find(|known| known.eq_ignore_ascii_case(requested.trim()))
        {
            Some(known) if !event_types.iter().any(|kept| kept == known) => {
                event_types.push((*known).to_owned());
            }
            Some(_) => {}
            None => problems.push(format!("{requested} is not an event type.")),
        }
    }
    let secret = match body.secret.map(|secret| secret.trim().to_owned()) {
        Some(secret) if !SECRET_LENGTHS.contains(&secret.len()) => {
            problems.push(format!(
                "The Secret field must hold {} to {} characters.",
                SECRET_LENGTHS.start(),
                SECRET_LENGTHS.end()
            ));
            String::new()
        }
        Some(secret) => secret,
        None => new_secret(),
    };
    if !problems.is_empty() {
        return Err(ApiError::Validation(vec![("webhook".to_owned(), problems)]));
    }
    Ok(WebhookSettings {
        name,
        url,
        secret,
        event_types,
        enabled: body.enabled.unwrap_or(true),
    })
}

/// 32 random bytes as hex.
fn new_secret() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    hex::encode(bytes)
}
