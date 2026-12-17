//! The dashboard's users (`/web/dashboard/users`), as jellyfin-web's:
//! every user with their last activity, administrators and disabled
//! users marked, a delete button asking first; and the add-user page
//! (`/web/dashboard/users/add`: name, password, library access), which
//! creates the user (`POST /Users/New`) and then sets their library
//! access (`POST /Users/{id}/Policy`), as jellyfin-web does.

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::CreateUserByName;
use foxden_model::generated::objects::UserDto;
use foxden_model::generated::objects::VirtualFolderInfo;
use leptos::prelude::*;
use serde_json::Map;
use serde_json::Value;

use crate::access_list;
use crate::access_list::AccessFieldset;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::config_form::Choice;
use crate::dashboard_nav::DashboardFrame;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// `GET /web/dashboard/users`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let users: Vec<UserDto> = state.api.get(&caller, "/Users").await?;
    let text = caller.translations();
    let title = text.get("HeaderUsers");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=DashboardPage::Users>
                    <p><a class="button" href="web/dashboard/users/add">{text.get("ButtonAddUser")}</a></p>
                    <ul class="user-list">
                        {users.into_iter().map(|user| view! { <UserRow user=user/> }).collect_view()}
                    </ul>
                </DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// One user: name, marks, last activity, delete.
#[component]
fn UserRow(user: UserDto) -> impl IntoView {
    let text = expect_context::<Translations>();
    let name = user.name.clone().unwrap_or_default();
    let policy = user.policy.unwrap_or_default();
    let last_seen = user.last_activity_date.map(|date| {
        let when = date.into_datetime().format("%Y-%m-%d %H:%M").to_string();
        text.format("LastSeen", &when)
    });
    let confirm = format!("delete-{}", user.id);
    let (open, cancel) = (confirm.clone(), confirm.clone());
    let action = format!("web/dashboard/users/{}/delete", user.id);
    view! {
        <li class="user-row">
            <span class="avatar">{name.chars().next().map(String::from).unwrap_or_default()}</span>
            <span class="user-text">
                <a href=format!("web/dashboard/users/{}/profile", user.id)><strong>{name.clone()}</strong></a>
                {policy.is_administrator.then(|| view! { <span class="pill">{text.get("FoxdenAdministrator")}</span> })}
                {policy.is_disabled.then(|| view! { <span class="pill">{text.get("FoxdenDisabled")}</span> })}
                {last_seen.map(|line| view! { <span class="muted">{line}</span> })}
            </span>
            <button class="button secondary" type="button" popovertarget=open>{text.get("Delete")}</button>
            <div class="menu confirm" id=confirm popover="auto">
                <p><strong>{text.format("DeleteName", &name)}</strong></p>
                <p>{text.get("DeleteUserConfirmation")}</p>
                <form method="post" action=action data-in-place="">
                    <button class="button danger" type="submit">{text.get("Delete")}</button>
                    <button class="button secondary" type="button" popovertarget=cancel popovertargetaction="hide">{text.get("ButtonCancel")}</button>
                </form>
            </div>
        </li>
    }
}

/// `POST /web/dashboard/users/{id}/delete`.
pub async fn delete(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    state.api.delete(&caller, &format!("/Users/{id}")).await?;
    Ok(Redirect::to(&caller.base().web("dashboard/users")).into_response())
}

/// `GET /web/dashboard/users/add`.
pub async fn show_add(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let libraries: Vec<VirtualFolderInfo> =
        state.api.get(&caller, "/Library/VirtualFolders").await?;
    let text = caller.translations();
    let title = text.get("HeaderAddUser");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=DashboardPage::Users>
                    <form class="settings-form" method="post" action="web/dashboard/users/add">
                        <label class="settings-field">
                            {text.get("LabelName")}
                            <input class="text-field" type="text" name="name" required="" autocomplete="off"/>
                        </label>
                        <label class="settings-field">
                            {text.get("LabelPassword")}
                            <input class="text-field" type="password" name="password" autocomplete="new-password"/>
                        </label>
                        <AccessFieldset list=access_list::libraries(library_choices(libraries)) policy=Value::Null/>
                        <button class="button" type="submit">{text.get("Save")}</button>
                    </form>
                </DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// `POST /web/dashboard/users/add`.
pub async fn add(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let form = PostedForm::parse(&body);
    let Some(name) = form.text("name") else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let request = CreateUserByName {
        name,
        password: form.value("password").map(str::to_owned),
    };
    let libraries: Vec<VirtualFolderInfo> =
        state.api.get(&caller, "/Library/VirtualFolders").await?;
    let user: Value = state.api.post(&caller, "/Users/New", &request).await?;
    let Some(id) = user.get("Id").and_then(Value::as_str).map(str::to_owned) else {
        return Ok(StatusCode::BAD_GATEWAY.into_response());
    };
    let mut policy = user
        .get("Policy")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    access_list::apply(
        &access_list::libraries(library_choices(libraries)),
        &mut policy,
        &form,
    );
    state
        .api
        .post_ignoring_answer(&caller, &format!("/Users/{id}/Policy"), &policy)
        .await?;
    Ok(Redirect::to(&caller.base().web(&format!("dashboard/users/{id}/profile"))).into_response())
}

/// The libraries as access choices (their item ids and names).
pub fn library_choices(libraries: Vec<VirtualFolderInfo>) -> Vec<Choice> {
    libraries
        .into_iter()
        .filter_map(|library| {
            Some(Choice {
                value: library.item_id?,
                label: library.name.unwrap_or_default(),
            })
        })
        .collect()
}
