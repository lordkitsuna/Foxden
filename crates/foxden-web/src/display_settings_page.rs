//! The display settings (`/web/settings/display`): our spoiler
//! protection (ADR 0039), kept with the user's display preferences, in a
//! plain form; the display language, kept in the browser as jellyfin-web
//! keeps it and in the cookie our pages are rendered by
//! (`local_fields::language_field`).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::local_fields;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::settings_store::SettingsStore;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::spoiler_protection;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// `GET /web/settings/display`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let text = caller.translations();
    let title = text.get("Settings");
    let language = local_fields::language_field(&caller, &shell.user_id, text);
    let spoilers = shell.spoilers;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::Display/>
                {spoiler_form(spoilers.enabled, text)}
                {language}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
        spoilers,
    };
    Ok(page_shell::render(page, body))
}

/// The spoiler protection's form.
fn spoiler_form(enabled: bool, text: Translations) -> impl IntoView + use<> {
    view! {
        <form class="settings-form" method="post" action="web/settings/display" data-in-place="">
            <label class="settings-toggle">
                <input type="checkbox" name="spoilers" value="true" checked=enabled/>
                {text.get("FoxdenSpoilerProtection")}
            </label>
            <p class="settings-hint">{text.get("FoxdenSpoilerProtectionHelp")}</p>
            <button class="button" type="submit">{text.get("Save")}</button>
        </form>
    }
}

/// `POST /web/settings/display`: stores the spoiler protection.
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
    let mut store = SettingsStore::load(&state.api, &caller).await?;
    store.set_pref(
        spoiler_protection::PREF_KEY,
        form.has("spoilers").to_string(),
    );
    store.save_preferences(&state.api, &caller).await?;
    Ok(Redirect::to(&caller.base().web("settings/display")).into_response())
}
