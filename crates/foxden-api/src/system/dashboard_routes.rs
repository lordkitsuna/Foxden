//! `DashboardController` (`Jellyfin.Api/Controllers/DashboardController.cs`):
//! plugin configuration pages. .NET plugins cannot load here; each
//! registered plugin with settings (ADR 0061) gets a generated page
//! (`plugin_settings_page`) and its controller, which jellyfin-web's
//! dashboard shows as the plugin's settings.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::SettingsSchema;
use foxden_core::ordinal_ignore_case;
use foxden_db::Plugin;
use foxden_model::JfGuid;
use foxden_model::generated::objects::ConfigurationPageInfo;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::system::plugin_routes;
use crate::system::plugin_settings_page;

/// The Dashboard routes.
pub const DASHBOARD_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/web/ConfigurationPage",
        endpoint: |filter| routing::on(filter, configuration_page),
    },
    ApiRoute {
        method: Method::GET,
        path: "/web/ConfigurationPages",
        endpoint: |filter| routing::on(filter, configuration_pages),
    },
];

/// A registered plugin with settings.
struct Configurable {
    plugin: Plugin,
    schema: SettingsSchema,
}

/// The registered plugins that have settings.
async fn configurable(state: &AppState) -> Result<Vec<Configurable>, ApiError> {
    let plugins = state.database.plugins().list().await?;
    let mut kept = Vec::new();
    for plugin in plugins {
        let schema = plugin_routes::stored_schema(&plugin);
        if !schema.settings().is_empty() {
            kept.push(Configurable { plugin, schema });
        }
    }
    Ok(kept)
}

/// `GET /web/ConfigurationPages?enableInMainMenu=`: a page per plugin
/// with settings, none in the main menu.
async fn configuration_pages(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let in_main_menu = query.optional_bool("enableInMainMenu")?;
    let mut pages = Vec::new();
    if in_main_menu != Some(true) {
        for Configurable { plugin, .. } in configurable(&state).await? {
            pages.push(ConfigurationPageInfo {
                display_name: Some(plugin.name.clone()),
                enable_in_main_menu: false,
                menu_icon: None,
                menu_section: None,
                name: plugin_settings_page::page_name(&plugin),
                plugin_id: Some(JfGuid::from(plugin.id)),
            });
        }
    }
    negotiation.json(&pages)
}

/// `GET /web/ConfigurationPage?name=` (anonymous): a plugin's page or
/// its controller (names compared as .NET's OrdinalIgnoreCase); 404 for
/// any other name.
async fn configuration_page(
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let name = query.get("name").unwrap_or_default();
    for Configurable { plugin, schema } in configurable(&state).await? {
        if ordinal_ignore_case::eq(&plugin_settings_page::page_name(&plugin), name) {
            let page = plugin_settings_page::html(&plugin, &schema);
            return Ok(([(header::CONTENT_TYPE, "text/html")], page).into_response());
        }
        if ordinal_ignore_case::eq(&plugin_settings_page::controller_name(&plugin), name) {
            let script = plugin_settings_page::CONTROLLER;
            return Ok(([(header::CONTENT_TYPE, "text/javascript")], script).into_response());
        }
    }
    Err(ApiError::Status(StatusCode::NOT_FOUND))
}
