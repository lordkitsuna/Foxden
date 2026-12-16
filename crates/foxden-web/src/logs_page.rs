//! The dashboard's logs, as jellyfin-web's: the slow response warning
//! settings and the server's log files, newest first
//! (`/web/dashboard/logs`), and one file's text
//! (`/web/dashboard/logs/{name}`, `GET /System/Logs/Log?name=`).

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::LogFile;
use leptos::prelude::*;
use serde_json::Value;

use crate::caller::Caller;
use crate::config_form;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::libraries_page;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::user_data_change;
use crate::web_state::WebState;

/// jellyfin-web's slow response settings.
fn slow_response_sections() -> Vec<ConfigSection> {
    vec![ConfigSection {
        title: "TabLogs",
        fields: vec![
            ConfigField::new(
                "EnableSlowResponseWarning",
                "LabelSlowResponseEnabled",
                FieldKind::Flag,
            ),
            ConfigField::new(
                "SlowResponseThresholdMs",
                "LabelSlowResponseTime",
                FieldKind::Number,
            ),
        ],
    }]
}

/// `GET /web/dashboard/logs`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let (config, logs) = futures_util::join!(
        state.api.get::<Value>(&caller, "/System/Configuration"),
        state.api.get::<Vec<LogFile>>(&caller, "/System/Logs"),
    );
    let (config, mut logs) = (config?, logs?);
    logs.sort_by(|left, right| {
        right
            .date_modified
            .into_datetime()
            .cmp(&left.date_modified.into_datetime())
    });
    let text = caller.translations();
    let content = move || {
        let form = config_form::render(
            slow_response_sections(),
            &config,
            "web/dashboard/logs",
            text,
        );
        let files = logs
            .into_iter()
            .map(|log| {
                let href = format!("web/dashboard/logs/{}", libraries_page::encoded(&log.name));
                let modified = log
                    .date_modified
                    .into_datetime()
                    .format("%Y-%m-%d %H:%M")
                    .to_string();
                view! {
                    <li>
                        <a href=href>{log.name}</a>
                        <span class="muted">{format!("{modified} · {} KB", log.size / 1024)}</span>
                    </li>
                }
            })
            .collect_view();
        view! {
            {form}
            <ul class="folder-list log-list">{files}</ul>
        }
    };
    Ok(dashboard_page::render_page(
        &state,
        &caller,
        shell,
        text.get("TabLogs"),
        DashboardPage::Logs,
        content,
    ))
}

/// `POST /web/dashboard/logs`: the slow response settings.
pub async fn save(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let mut config: Value = state.api.get(&caller, "/System/Configuration").await?;
    config_form::apply(
        &slow_response_sections(),
        &mut config,
        &PostedForm::parse(&body),
    );
    state
        .api
        .post_ignoring_answer(&caller, "/System/Configuration", &config)
        .await?;
    Ok(Redirect::to(&caller.base().web("dashboard/logs")).into_response())
}

/// `GET /web/dashboard/logs/{name}`.
pub async fn show_file(
    State(state): State<WebState>,
    Path(name): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let path = format!("/System/Logs/Log?name={}", libraries_page::encoded(&name));
    let contents = state.api.get_text(&caller, &path).await?;
    let content = move || view! { <pre class="log-text">{contents}</pre> };
    Ok(dashboard_page::render_page(
        &state,
        &caller,
        shell,
        &name,
        DashboardPage::Logs,
        content,
    ))
}
