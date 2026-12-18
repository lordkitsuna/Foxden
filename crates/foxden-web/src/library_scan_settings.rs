//! Our own library scan settings (`/foxden/Library/Settings`, P23.8q) on
//! the dashboard's library display page: whether disc folders number the
//! discs of badly tagged albums.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

const API_PATH: &str = "/foxden/Library/Settings";
/// The display page, below the web root.
const PAGE: &str = "dashboard/libraries/display";

/// The settings, as the API keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LibraryScanSettings {
    disc_folders: bool,
}

impl LibraryScanSettings {
    /// The server's settings.
    ///
    /// # Errors
    /// The API call fails.
    pub async fn load(api: &ApiClient, caller: &Caller) -> Result<Self, ApiFailure> {
        api.get(caller, API_PATH).await
    }

    /// The section: the switch and its own save button.
    pub fn section(self, text: Translations) -> impl IntoView + use<> {
        view! {
            <form class="settings-form" method="post" action=format!("web/{PAGE}/scan") data-in-place="">
                <h2>{text.get("FoxdenDiscFoldersHeader")}</h2>
                <label class="settings-toggle">
                    <input type="checkbox" name="disc-folders" value="true" checked=self.disc_folders/>
                    {text.get("FoxdenDiscFolders")}
                </label>
                <p class="settings-hint">{text.get("FoxdenDiscFoldersHelp")}</p>
                <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
            </form>
        }
    }
}

/// `POST /web/dashboard/libraries/display/scan`.
pub async fn save(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let settings = LibraryScanSettings {
        disc_folders: form.value("disc-folders") == Some("true"),
    };
    state
        .api
        .post_ignoring_answer(&caller, API_PATH, &settings)
        .await?;
    Ok(Redirect::to(&caller.base().web(PAGE)).into_response())
}
