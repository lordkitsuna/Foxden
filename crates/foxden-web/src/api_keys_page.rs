//! The dashboard's API keys (`/web/dashboard/keys`), as jellyfin-web's:
//! every key with its app and date issued, Revoke asked first; a form
//! creating one for a named app (`POST /Auth/Keys?app=`).

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::AuthenticationInfo;
use foxden_model::generated::objects::AuthenticationInfoQueryResult;
use leptos::prelude::*;

use crate::caller::Caller;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::libraries_page;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// `GET /web/dashboard/keys`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let keys: AuthenticationInfoQueryResult = state.api.get(&caller, "/Auth/Keys").await?;
    let text = caller.translations();
    let content = move || {
        let rows = keys
            .items
            .into_iter()
            .enumerate()
            .map(|(index, key)| key_row(index, key, text))
            .collect_view();
        view! {
            <p class="settings-hint">{text.get("HeaderApiKeysHelp")}</p>
            <form class="settings-form config-form" method="post" action="web/dashboard/keys" data-in-place="">
                <label class="settings-field">
                    {text.get("LabelAppName")}
                    <input class="text-field" type="text" name="app" required=""/>
                    <span class="settings-hint">{text.get("LabelAppNameExample")}</span>
                </label>
                <button class="button" type="submit">{text.get("HeaderNewApiKey")}</button>
            </form>
            <div class="table-scroll">
            <table class="activity-table">
                <thead>
                    <tr>
                        <th>{text.get("HeaderApiKey")}</th>
                        <th>{text.get("HeaderApp")}</th>
                        <th>{text.get("HeaderDateIssued")}</th>
                        <th></th>
                    </tr>
                </thead>
                <tbody>{rows}</tbody>
            </table>
            </div>
        }
    };
    Ok(dashboard_page::render_page(
        &state,
        &caller,
        shell,
        text.get("HeaderApiKeys"),
        DashboardPage::Keys,
        content,
    ))
}

/// One key and its Revoke button.
fn key_row(index: usize, key: AuthenticationInfo, text: Translations) -> impl IntoView + use<> {
    let token = key.access_token.unwrap_or_default();
    let revoke = format!("revoke-key-{index}");
    let action = format!(
        "web/dashboard/keys/{}/revoke",
        libraries_page::encoded(&token)
    );
    let issued = key
        .date_created
        .into_datetime()
        .format("%Y-%m-%d %H:%M")
        .to_string();
    view! {
        <tr>
            <td><code>{token}</code></td>
            <td>{key.app_name.unwrap_or_default()}</td>
            <td class="muted">{issued}</td>
            <td>
                <button class="button secondary" type="button" popovertarget=revoke.clone()>{text.get("ButtonRevoke")}</button>
                <div class="menu confirm" id=revoke popover="auto">
                    <p><strong>{text.get("HeaderConfirmRevokeApiKey")}</strong></p>
                    <p>{text.get("MessageConfirmRevokeApiKey")}</p>
                    <form method="post" action=action data-in-place="">
                        <button class="button danger" type="submit">{text.get("ButtonRevoke")}</button>
                    </form>
                </div>
            </td>
        </tr>
    }
}

/// `POST /web/dashboard/keys` (`app`).
pub async fn create(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some(app) = PostedForm::parse(&body).text("app") else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let path = format!("/Auth/Keys?app={}", libraries_page::encoded(&app));
    state.api.post_empty(&caller, &path).await?;
    Ok(Redirect::to(&caller.base().web("dashboard/keys")).into_response())
}

/// `POST /web/dashboard/keys/{key}/revoke`.
pub async fn revoke(
    State(state): State<WebState>,
    Path(key): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    state
        .api
        .delete(&caller, &format!("/Auth/Keys/{key}"))
        .await?;
    Ok(Redirect::to(&caller.base().web("dashboard/keys")).into_response())
}
