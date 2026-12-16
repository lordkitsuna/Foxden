//! The dashboard's plugins (`/web/dashboard/plugins`, ADR 0061): every
//! registered plugin with its image, version, developer, state and
//! description; Settings (`plugin_page`), Enable or Disable, Uninstall
//! (asked first). Plugins are separate programs that register
//! themselves; nothing installs here.

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::Value;

use crate::caller::Caller;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// A plugin as `/foxden/Plugins` answers it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct RegisteredPlugin {
    /// Its GUID, in Jellyfin's `N` form.
    pub id: String,
    pub name: String,
    /// As `/Plugins` gives it.
    pub version: String,
    pub description: String,
    /// Its developer.
    pub owner: String,
    /// The settings schema (an array of settings).
    pub settings: Value,
    pub enabled: bool,
    pub has_image: bool,
}

impl RegisteredPlugin {
    /// Whether it has a settings page.
    pub fn has_settings(&self) -> bool {
        self.settings
            .as_array()
            .is_some_and(|settings| !settings.is_empty())
    }
}

/// `GET /web/dashboard/plugins`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let plugins: Vec<RegisteredPlugin> = state.api.get(&caller, "/foxden/Plugins").await?;
    let text = caller.translations();
    let content = move || {
        let empty = plugins
            .is_empty()
            .then(|| view! { <p class="settings-hint">{text.get("FoxdenNoPlugins")}</p> });
        let mut rows = Vec::new();
        for plugin in plugins {
            rows.push(plugin_row(plugin, text));
        }
        view! {
            <p class="settings-hint">{text.get("FoxdenPluginsHelp")}</p>
            {empty}
            <div class="plugin-list">{rows}</div>
        }
    };
    Ok(dashboard_page::render_page(
        &state,
        &caller,
        shell,
        text.get("TabPlugins"),
        DashboardPage::Plugins,
        content,
    ))
}

/// One plugin and its buttons, each named with the plugin.
fn plugin_row(plugin: RegisteredPlugin, text: Translations) -> impl IntoView + use<> {
    let base = format!("web/dashboard/plugins/{}", plugin.id);
    let confirm = format!("uninstall-plugin-{}", plugin.id);
    let image = plugin.has_image.then(|| {
        let source = format!("Plugins/{}/{}/Image", plugin.id, plugin.version);
        view! { <img class="plugin-image" src=source alt="" loading="lazy"/> }
    });
    let settings = plugin.has_settings().then(|| {
        let label = format!("{} {}", text.get("Settings"), plugin.name);
        view! { <a class="button secondary" href=base.clone() aria-label=label>{text.get("Settings")}</a> }
    });
    let (toggle, toggle_label) = if plugin.enabled {
        ("disable", "DisablePlugin")
    } else {
        ("enable", "EnablePlugin")
    };
    let toggle_name = format!("{} {}", text.get(toggle_label), plugin.name);
    let uninstall_name = format!("{} {}", text.get("ButtonUninstall"), plugin.name);
    let question = text.format("UninstallPluginConfirmation", &plugin.name);
    let state = if plugin.enabled {
        text.get("LabelInstalled")
    } else {
        text.get("FoxdenDisabled")
    };
    let developer = (!plugin.owner.is_empty()).then(|| {
        view! { " · "{text.get("LabelDeveloper")}" "{plugin.owner} }
    });
    view! {
        <section class="plugin-card">
            {image}
            <div class="plugin-details">
                <h2>{plugin.name}</h2>
                <p class="muted">{text.get("LabelVersion")}" "{plugin.version}{developer}" · "{state}</p>
                <p>{plugin.description}</p>
                <div class="plugin-actions">
                    {settings}
                    <form method="post" action=format!("{base}/{toggle}") data-in-place="" class="inline-form">
                        <button class="button secondary" type="submit" aria-label=toggle_name>{text.get(toggle_label)}</button>
                    </form>
                    <button class="button secondary" type="button" popovertarget=confirm.clone() aria-label=uninstall_name>{text.get("ButtonUninstall")}</button>
                    <div class="menu confirm" id=confirm popover="auto">
                        <p><strong>{question}</strong></p>
                        <form method="post" action=format!("{base}/uninstall") data-in-place="">
                            <button class="button danger" type="submit">{text.get("ButtonUninstall")}</button>
                        </form>
                    </div>
                </div>
            </div>
        </section>
    }
}

/// `POST /web/dashboard/plugins/{id}/{action}`: `enable`, `disable` or
/// `uninstall`.
pub async fn act(
    State(state): State<WebState>,
    Path((id, action)): Path<(String, String)>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let plugin: RegisteredPlugin = state
        .api
        .get(&caller, &format!("/foxden/Plugins/{id}"))
        .await?;
    let versioned = format!("/Plugins/{id}/{}", plugin.version);
    match action.as_str() {
        "enable" => {
            state
                .api
                .post_empty(&caller, &format!("{versioned}/Enable"))
                .await?
        }
        "disable" => {
            state
                .api
                .post_empty(&caller, &format!("{versioned}/Disable"))
                .await?
        }
        "uninstall" => state.api.delete(&caller, &versioned).await?,
        _ => return Ok(StatusCode::NOT_FOUND.into_response()),
    }
    Ok(Redirect::to(&caller.base().web("dashboard/plugins")).into_response())
}
