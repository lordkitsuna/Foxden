//! `/Plugins` (Jellyfin's `PluginsController`), answered from the
//! plugins that registered themselves (ADR 0061, `/foxden/Plugins`): the
//! list, enable and disable (an event the plugin follows; nothing is
//! loaded or unloaded here), uninstall (the registration forgotten),
//! the configuration (read and written as the plugin's settings schema
//! allows), the image and the manifest. Administrators only, except
//! the image (anonymous, as in Jellyfin).

use axum::Json;
use axum::body::Body;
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
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::enums::PluginStatus;
use foxden_model::generated::objects::PluginInfo;
use serde::Serialize;
use serde_json::Value;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::RequiresElevation;
use crate::events::server_event::PluginEvent;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::users::user_checks;

/// The `targetAbi` manifests give: the Jellyfin version served.
pub const TARGET_ABI: &str = "10.11.11.0";

/// The `/Plugins` routes.
pub const PLUGIN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Plugins",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Plugins/{pluginId}",
        endpoint: |filter| routing::on(filter, uninstall),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Plugins/{pluginId}/{version}",
        endpoint: |filter| routing::on(filter, uninstall_version),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Plugins/{pluginId}/{version}/Disable",
        endpoint: |filter| routing::on(filter, disable),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Plugins/{pluginId}/{version}/Enable",
        endpoint: |filter| routing::on(filter, enable),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Plugins/{pluginId}/{version}/Image",
        endpoint: |filter| routing::on(filter, image),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Plugins/{pluginId}/Configuration",
        endpoint: |filter| routing::on(filter, configuration),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Plugins/{pluginId}/Configuration",
        endpoint: |filter| routing::on(filter, update_configuration),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Plugins/{pluginId}/Manifest",
        endpoint: |filter| routing::on(filter, manifest),
    },
];

/// Jellyfin's `PluginManifest`, as `/Plugins/{pluginId}/Manifest`
/// answers it (camelCase, as Jellyfin writes `meta.json`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginManifest {
    category: String,
    changelog: String,
    description: String,
    guid: JfGuid,
    name: String,
    overview: String,
    owner: String,
    target_abi: &'static str,
    timestamp: JfDateTime,
    version: String,
    status: PluginStatus,
    auto_update: bool,
    image_path: Option<&'static str>,
    assemblies: [String; 0],
}

/// `plugin` as `/Plugins` lists it.
pub fn plugin_info(plugin: &Plugin) -> PluginInfo {
    PluginInfo {
        can_uninstall: true,
        configuration_file_name: None,
        description: plugin.description.clone(),
        has_image: plugin.has_image,
        id: JfGuid::from(plugin.id),
        name: plugin.name.clone(),
        status: status(plugin),
        version: plugin.version.clone(),
    }
}

fn status(plugin: &Plugin) -> PluginStatus {
    if plugin.enabled {
        PluginStatus::Active
    } else {
        PluginStatus::Disabled
    }
}

/// `plugin` as events name it.
pub fn plugin_event(plugin: &Plugin) -> PluginEvent {
    PluginEvent {
        id: JfGuid::from(plugin.id),
        name: plugin.name.clone(),
        version: plugin.version.clone(),
    }
}

/// A version's numbers, as .NET's `Version.Parse` reads them (2 to 4
/// whole numbers); none when it is not one.
pub fn version_parts(text: &str) -> Option<Vec<u32>> {
    let mut parts = Vec::new();
    for part in text.trim().split('.') {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let number: u32 = part
            .parse()
            .ok()
            .filter(|number| i32::try_from(*number).is_ok())?;
        parts.push(number);
    }
    (2..=4).contains(&parts.len()).then_some(parts)
}

/// `text` as .NET's `Version.ToString` writes it back (`01.2` as `1.2`);
/// none when it is not a version.
pub fn canonical_version(text: &str) -> Option<String> {
    let parts = version_parts(text)?;
    let mut written = Vec::new();
    for part in parts {
        written.push(part.to_string());
    }
    Some(written.join("."))
}

/// The plugin `raw_id`, or a 404 (a 400 for a malformed id).
async fn find(state: &AppState, raw_id: &str) -> Result<Plugin, ApiError> {
    let id = user_checks::route_guid("pluginId", raw_id)?;
    state
        .database
        .plugins()
        .get(id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// The plugin `raw_id` at `version` (as .NET compares versions), or a
/// 404 (a 400 for a malformed id or version).
async fn find_version(state: &AppState, raw_id: &str, version: &str) -> Result<Plugin, ApiError> {
    let Some(wanted) = version_parts(version) else {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    };
    let plugin = find(state, raw_id).await?;
    if version_parts(&plugin.version).is_some_and(|parts| parts == wanted) {
        Ok(plugin)
    } else {
        Err(ApiError::Status(StatusCode::NOT_FOUND))
    }
}

/// `GET /Plugins`: every plugin, by name.
async fn list(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let plugins = state.database.plugins().list().await?;
    let mut infos = Vec::new();
    for plugin in &plugins {
        infos.push(plugin_info(plugin));
    }
    Ok(Json(infos).into_response())
}

/// `DELETE /Plugins/{pluginId}`: forgets the plugin; 204.
async fn uninstall(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
) -> Result<Response, ApiError> {
    let plugin = find(&state, &plugin_id).await?;
    forget(&state, &plugin).await
}

/// `DELETE /Plugins/{pluginId}/{version}`: as `uninstall`, at that version.
async fn uninstall_version(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path((plugin_id, version)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let plugin = find_version(&state, &plugin_id, &version).await?;
    forget(&state, &plugin).await
}

async fn forget(state: &AppState, plugin: &Plugin) -> Result<Response, ApiError> {
    let plugins = state.database.plugins();
    if plugins.delete(plugin.id, Some(&plugin.version)).await? {
        server_events::publish(state, ServerEvent::PluginUninstalled(plugin_event(plugin)));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Plugins/{pluginId}/{version}/Enable`; 204.
async fn enable(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path((plugin_id, version)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    set_enabled(&state, &plugin_id, &version, true).await
}

/// `POST /Plugins/{pluginId}/{version}/Disable`; 204.
async fn disable(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path((plugin_id, version)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    set_enabled(&state, &plugin_id, &version, false).await
}

/// Enables or disables the plugin; an event when that changes its state.
async fn set_enabled(
    state: &AppState,
    plugin_id: &str,
    version: &str,
    enabled: bool,
) -> Result<Response, ApiError> {
    let plugin = find_version(state, plugin_id, version).await?;
    let plugins = state.database.plugins();
    if plugins
        .set_enabled(plugin.id, &plugin.version, enabled)
        .await?
    {
        let event = plugin_event(&plugin);
        let event = if enabled {
            ServerEvent::PluginEnabled(event)
        } else {
            ServerEvent::PluginDisabled(event)
        };
        server_events::publish(state, event);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /Plugins/{pluginId}/{version}/Image`: the image the plugin
/// registered, as an attachment; anyone may ask (Jellyfin's action is
/// `[AllowAnonymous]`: the spec's elevation is its controller's, and the
/// dashboard's `<img>` sends no token). Revalidated by an
/// `ETag` from the plugin's last change (304 without reading the image).
async fn image(
    State(state): State<AppState>,
    Path((plugin_id, version)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let plugin = find_version(&state, &plugin_id, &version).await?;
    let tag = format!("\"{}\"", plugin.updated_at.timestamp_micros());
    let cached = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|wanted| wanted.split(',').any(|candidate| candidate.trim() == tag));
    if plugin.has_image && cached {
        let response = Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, tag)
            .header(header::CACHE_CONTROL, "public, no-cache")
            .body(Body::empty())
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        return Ok(response);
    }
    let Some(image) = state.database.plugins().image(plugin.id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let response = Response::builder()
        .header(header::CONTENT_TYPE, image.content_type)
        .header(header::CONTENT_DISPOSITION, "attachment")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ETAG, tag)
        .header(header::CACHE_CONTROL, "public, no-cache")
        .body(Body::from(image.bytes))
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(response)
}

/// `GET /Plugins/{pluginId}/Configuration`: every setting's value (its
/// default until one is saved).
async fn configuration(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
) -> Result<Response, ApiError> {
    let plugin = find(&state, &plugin_id).await?;
    let schema = stored_schema(&plugin);
    Ok(Json(schema.values(&plugin.configuration)).into_response())
}

/// `POST /Plugins/{pluginId}/Configuration`: saves the values the body
/// gives (absent settings at their default, unknown keys ignored); 204,
/// or a 400 naming each value that does not fit its setting.
async fn update_configuration(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let plugin = find(&state, &plugin_id).await?;
    let posted: Value = serde_json::from_slice(&body).map_err(|error| {
        ApiError::Validation(vec![("configuration".to_owned(), vec![error.to_string()])])
    })?;
    let values = stored_schema(&plugin)
        .checked(&posted)
        .map_err(|problems| ApiError::Validation(vec![("configuration".to_owned(), problems)]))?;
    let values = Value::Object(values);
    if state
        .database
        .plugins()
        .set_configuration(plugin.id, &values)
        .await?
    {
        let event = ServerEvent::PluginConfigurationChanged(plugin_event(&plugin));
        server_events::publish(&state, event);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Plugins/{pluginId}/Manifest`: the plugin as Jellyfin's
/// `meta.json` describes one.
async fn manifest(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
) -> Result<Response, ApiError> {
    let plugin = find(&state, &plugin_id).await?;
    let manifest = PluginManifest {
        status: status(&plugin),
        image_path: plugin.has_image.then_some("image"),
        category: plugin.category,
        changelog: plugin.changelog,
        description: plugin.description,
        guid: JfGuid::from(plugin.id),
        name: plugin.name,
        overview: plugin.overview,
        owner: plugin.owner,
        target_abi: TARGET_ABI,
        timestamp: JfDateTime::from(plugin.updated_at),
        version: plugin.version,
        auto_update: false,
        assemblies: [],
    };
    Ok(Json(manifest).into_response())
}

/// The plugin's schema (checked when it registered; empty if it no
/// longer reads, which only a schema change of ours could cause).
pub fn stored_schema(plugin: &Plugin) -> SettingsSchema {
    SettingsSchema::parse(&plugin.settings_schema).unwrap_or_else(|problems| {
        tracing::warn!(plugin = %plugin.id, ?problems, "a stored settings schema no longer reads");
        SettingsSchema::default()
    })
}
