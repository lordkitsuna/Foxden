//! The dashboard's devices (`/web/dashboard/devices`), as jellyfin-web's:
//! every device with its name (the custom one first), app, last user and
//! last activity; Edit renames it (`POST /Devices/Options`), Delete signs
//! it out (`DELETE /Devices`), both asked in popovers; Delete All signs
//! out every device but this one.

use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::DeviceInfoDto;
use foxden_model::generated::objects::DeviceInfoDtoQueryResult;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::libraries_page;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// `GET /web/dashboard/devices`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let devices: DeviceInfoDtoQueryResult = state.api.get(&caller, "/Devices").await?;
    let text = caller.translations();
    let content = move || {
        let rows = devices
            .items
            .into_iter()
            .enumerate()
            .map(|(index, device)| device_row(index, device, text))
            .collect_view();
        view! {
            <div class="dashboard-actions">
                <button class="button secondary" type="button" popovertarget="delete-devices">{text.get("DeleteAll")}</button>
            </div>
            <div class="menu confirm" id="delete-devices" popover="auto">
                <p><strong>{text.get("HeaderDeleteDevices")}</strong></p>
                <p>{text.get("DeleteDevicesConfirmation")}</p>
                <form method="post" action="web/dashboard/devices/delete-all" data-in-place="">
                    <button class="button danger" type="submit">{text.get("DeleteAll")}</button>
                </form>
            </div>
            <ul class="user-list">{rows}</ul>
        }
    };
    Ok(dashboard_page::render_page(
        &state,
        &caller,
        shell,
        text.get("HeaderDevices"),
        DashboardPage::Devices,
        content,
    ))
}

/// One device and its buttons.
fn device_row(index: usize, device: DeviceInfoDto, text: Translations) -> impl IntoView + use<> {
    let id = device.id.clone().unwrap_or_default();
    let query = libraries_page::encoded(&id);
    let name = device
        .custom_name
        .clone()
        .or(device.name.clone())
        .unwrap_or_default();
    let app = [device.app_name.clone(), device.app_version.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<String>>()
        .join(" ");
    let last = device
        .date_last_activity
        .map(|date| date.into_datetime().format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let (edit, delete) = (
        format!("edit-device-{index}"),
        format!("delete-device-{index}"),
    );
    view! {
        <li class="user-row library-row">
            <span class="user-text">
                <strong>{name.clone()}</strong>
                <span class="muted">{app}</span>
                <span>{device.last_user_name.unwrap_or_default()}</span>
                <span class="muted">{format!("{} {last}", text.get("LastActive"))}</span>
            </span>
            <span class="dashboard-actions">
                <button class="button secondary" type="button" popovertarget=edit.clone()>{text.get("Edit")}</button>
                <button class="button secondary" type="button" popovertarget=delete.clone()>{text.get("Delete")}</button>
            </span>
            <div class="menu confirm" id=edit popover="auto">
                <form class="settings-form" method="post" action=format!("web/dashboard/devices/rename?id={query}") data-in-place="">
                    <label class="settings-field">
                        {text.get("LabelDevice")}
                        <input class="text-field" type="text" name="name" value=name/>
                    </label>
                    <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
                </form>
            </div>
            <div class="menu confirm" id=delete popover="auto">
                <p><strong>{text.get("HeaderDeleteDevice")}</strong></p>
                <p>{text.get("DeleteDeviceConfirmation")}</p>
                <form method="post" action=format!("web/dashboard/devices/delete?id={query}") data-in-place="">
                    <button class="button danger" type="submit">{text.get("Delete")}</button>
                </form>
            </div>
        </li>
    }
}

/// The device a form names.
#[derive(Debug, Default, Deserialize)]
pub struct DeviceQuery {
    #[serde(default)]
    id: String,
}

/// `POST /web/dashboard/devices/rename?id=` (`name`; empty: the device's
/// own name again).
pub async fn rename(
    State(state): State<WebState>,
    Query(query): Query<DeviceQuery>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    let name = PostedForm::parse(&body).text("name");
    change(&state, &caller, &headers, async {
        let options = serde_json::json!({ "CustomName": name });
        let path = format!("/Devices/Options?id={}", libraries_page::encoded(&query.id));
        state
            .api
            .post_ignoring_answer(&caller, &path, &options)
            .await
    })
    .await
}

/// `POST /web/dashboard/devices/delete?id=`.
pub async fn delete(
    State(state): State<WebState>,
    Query(query): Query<DeviceQuery>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    change(&state, &caller, &headers, async {
        let path = format!("/Devices?id={}", libraries_page::encoded(&query.id));
        state.api.delete(&caller, &path).await
    })
    .await
}

/// `POST /web/dashboard/devices/delete-all`: every device but this one.
pub async fn delete_all(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    change(&state, &caller, &headers, async {
        let devices: DeviceInfoDtoQueryResult = state.api.get(&caller, "/Devices").await?;
        for device in devices.items {
            let Some(id) = device.id.filter(|id| id != caller.device_id()) else {
                continue;
            };
            let path = format!("/Devices?id={}", libraries_page::encoded(&id));
            state.api.delete(&caller, &path).await?;
        }
        Ok(())
    })
    .await
}

/// Runs an administrator's change, then back to the list.
async fn change(
    state: &WebState,
    caller: &Caller,
    headers: &HeaderMap,
    change: impl Future<Output = Result<(), ApiFailure>>,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, caller).await?;
    change.await?;
    Ok(Redirect::to(&caller.base().web("dashboard/devices")).into_response())
}
