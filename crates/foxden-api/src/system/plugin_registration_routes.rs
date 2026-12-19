//! `/foxden/Plugins` (ADR 0061, our extension): plugins, separate processes
//! acting with an API key, register themselves here (again at each
//! start: the configuration, image and state are kept), and the
//! dashboard reads them with their settings schema. `/Plugins` answers
//! Jellyfin's clients from these registrations.

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::SettingsSchema;
use foxden_db::Plugin;
use foxden_db::PluginImage;
use foxden_db::PluginRegistration;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::system::plugin_routes;
use crate::users::user_checks;

/// The longest name, owner or category.
const MAX_NAME_LENGTH: usize = 200;
/// The longest description.
const MAX_DESCRIPTION_LENGTH: usize = 2_000;
/// The longest overview or changelog.
const MAX_TEXT_LENGTH: usize = 20_000;
/// The largest image.
const MAX_IMAGE: usize = 1024 * 1024;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const PLUGIN_REGISTRATION_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Plugins",
        summary: "The registered outside plugins.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The plugins.",
            foxden_openapi::schema::<Vec<PluginDto>>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Plugins",
        summary: "Registers an outside plugin (or updates it, by id).",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<RegistrationBody>)),
        answers: &[AnswerDoc::json(
            200,
            "The plugin.",
            foxden_openapi::schema::<PluginDto>,
        )],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Plugins/{pluginId}",
        summary: "One registered plugin.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The plugin.", foxden_openapi::schema::<PluginDto>),
            AnswerDoc::status(404, "No such plugin."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Plugins/{pluginId}/Image",
        summary: "Sets a plugin's picture (up to 1 MiB).",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Image),
        answers: &[
            AnswerDoc::status(204, "Saved."),
            AnswerDoc::status(404, "No such plugin."),
        ],
    },
];

/// The registration routes.
pub const PLUGIN_REGISTRATION_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Plugins",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Plugins",
        endpoint: |filter| routing::on(filter, register),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Plugins/{pluginId}",
        endpoint: |filter| routing::on(filter, get),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Plugins/{pluginId}/Image",
        endpoint: |filter| routing::on(filter, set_image),
    },
];

/// What a plugin sends to register.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct RegistrationBody {
    id: Option<JfGuid>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    overview: String,
    #[serde(default)]
    owner: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    changelog: String,
    /// The settings schema (`foxden_core::SettingsSchema`); none when absent.
    #[serde(default = "no_settings")]
    settings: Value,
}

fn no_settings() -> Value {
    Value::Array(Vec::new())
}

/// A registered plugin on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct PluginDto {
    id: JfGuid,
    name: String,
    version: String,
    description: String,
    overview: String,
    owner: String,
    category: String,
    changelog: String,
    settings: Value,
    enabled: bool,
    has_image: bool,
    registered_at: JfDateTime,
    updated_at: JfDateTime,
}

impl PluginDto {
    fn from_plugin(plugin: Plugin) -> Self {
        Self {
            id: JfGuid::from(plugin.id),
            name: plugin.name,
            version: plugin.version,
            description: plugin.description,
            overview: plugin.overview,
            owner: plugin.owner,
            category: plugin.category,
            changelog: plugin.changelog,
            settings: plugin.settings_schema,
            enabled: plugin.enabled,
            has_image: plugin.has_image,
            registered_at: JfDateTime::from(plugin.registered_at),
            updated_at: JfDateTime::from(plugin.updated_at),
        }
    }
}

/// `GET /foxden/Plugins`: every plugin with its settings schema, by name.
async fn list(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let plugins = state.database.plugins().list().await?;
    let mut dtos = Vec::new();
    for plugin in plugins {
        dtos.push(PluginDto::from_plugin(plugin));
    }
    Ok(Json(dtos).into_response())
}

/// `GET /foxden/Plugins/{pluginId}`.
async fn get(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("pluginId", &plugin_id)?;
    let Some(plugin) = state.database.plugins().get(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    Ok(Json(PluginDto::from_plugin(plugin)).into_response())
}

/// `POST /foxden/Plugins`: registers a plugin (`Id`, `Name`, `Version` as
/// .NET writes one, `Description`, `Overview`, `Owner`, `Category`,
/// `Changelog`, `Settings`), answered as stored; `PluginInstalled` the
/// first time, `PluginUpdated` for another version. A problem is a 400
/// naming it.
async fn register(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<RegistrationBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("plugin"))?;
    let registration = checked(body)?;
    let registered = state.database.plugins().register(&registration).await?;
    let event = plugin_routes::plugin_event(&registered.plugin);
    match registered.previous_version {
        None => server_events::publish(&state, ServerEvent::PluginInstalled(event)),
        Some(previous) if previous != registered.plugin.version => {
            server_events::publish(&state, ServerEvent::PluginUpdated(event));
        }
        Some(_) => {}
    }
    Ok(Json(PluginDto::from_plugin(registered.plugin)).into_response())
}

/// `POST /foxden/Plugins/{pluginId}/Image`: the body is the image (PNG,
/// JPEG, WebP or GIF, up to 1 MiB, its `Content-Type` matching); 204.
async fn set_image(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("pluginId", &plugin_id)?;
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let Some(content_type) = image_type(content_type, &body) else {
        let problem = "The body must be a PNG, JPEG, WebP or GIF image (as its Content-Type says) up to 1 MiB.";
        return Err(ApiError::Validation(vec![(
            "image".to_owned(),
            vec![problem.to_owned()],
        )]));
    };
    let image = PluginImage {
        bytes: body.to_vec(),
        content_type: content_type.to_owned(),
    };
    if !state.database.plugins().set_image(id, &image).await? {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The image type `content_type` names when `bytes` are such an image
/// of at most `MAX_IMAGE` bytes (no SVG: it may hold scripts).
fn image_type(content_type: &str, bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() > MAX_IMAGE {
        return None;
    }
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let (name, fits): (&'static str, bool) = match essence.as_str() {
        "image/png" => ("image/png", bytes.starts_with(b"\x89PNG\r\n\x1a\n")),
        "image/jpeg" => ("image/jpeg", bytes.starts_with(&[0xff, 0xd8, 0xff])),
        "image/webp" => (
            "image/webp",
            bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
        ),
        "image/gif" => (
            "image/gif",
            bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        ),
        _ => return None,
    };
    fits.then_some(name)
}

/// The registration `body` asks for, or a 400 naming what is wrong.
fn checked(body: RegistrationBody) -> Result<PluginRegistration, ApiError> {
    let mut problems = Vec::new();
    let id = body.id.map(JfGuid::into_uuid).filter(|id| !id.is_nil());
    if id.is_none() {
        problems.push("The Id field must be a GUID other than zero.".to_owned());
    }
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH {
        problems.push(format!(
            "The Name field must hold 1 to {MAX_NAME_LENGTH} characters."
        ));
    }
    let version = plugin_routes::canonical_version(&body.version);
    if version.is_none() {
        problems.push(
            "The Version field must be 2 to 4 whole numbers joined by dots (1.0.0).".to_owned(),
        );
    }
    let limits = [
        ("Description", &body.description, MAX_DESCRIPTION_LENGTH),
        ("Overview", &body.overview, MAX_TEXT_LENGTH),
        ("Owner", &body.owner, MAX_NAME_LENGTH),
        ("Category", &body.category, MAX_NAME_LENGTH),
        ("Changelog", &body.changelog, MAX_TEXT_LENGTH),
    ];
    for (field, text, longest) in limits {
        if text.chars().count() > longest {
            problems.push(format!(
                "The {field} field holds up to {longest} characters."
            ));
        }
    }
    let settings = match SettingsSchema::parse(&body.settings) {
        Ok(schema) => {
            serde_json::to_value(&schema).map_err(|error| ApiError::Internal(error.to_string()))?
        }
        Err(schema_problems) => {
            problems.extend(schema_problems);
            Value::Null
        }
    };
    let (Some(id), Some(version), true) = (id, version, problems.is_empty()) else {
        return Err(ApiError::Validation(vec![("plugin".to_owned(), problems)]));
    };
    Ok(PluginRegistration {
        id,
        name,
        version,
        description: body.description,
        overview: body.overview,
        owner: body.owner,
        category: body.category,
        changelog: body.changelog,
        settings_schema: settings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_must_be_what_they_claim() {
        let png = b"\x89PNG\r\n\x1a\nrest";
        assert_eq!(image_type("image/png", png), Some("image/png"));
        assert_eq!(
            image_type("IMAGE/PNG; q=1", png),
            Some("image/png"),
            "parameters and case"
        );
        assert_eq!(image_type("image/jpeg", png), None, "not a JPEG");
        assert_eq!(image_type("image/svg+xml", b"<svg/>"), None, "no SVG");
        let large = vec![0_u8; MAX_IMAGE + 1];
        assert_eq!(image_type("image/png", &large), None, "too large");
    }
}
