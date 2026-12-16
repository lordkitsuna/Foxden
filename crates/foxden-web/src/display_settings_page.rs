//! The display settings (`/web/settings/display`): our spoiler
//! protection (ADR 0039) and jellyfin-web's theme songs and videos (kept
//! in the browser there; with the user's display preferences here, as
//! the server decides what a page plays), in a plain form; the display language, kept in the browser as jellyfin-web
//! keeps it and in the cookie our pages are rendered by
//! (`local_fields::display_fields`), with the screensaver's settings.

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
use crate::theme_media;
use crate::theme_media::ThemeChoice;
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
    let language = local_fields::display_fields(&caller, &shell.user_id, text);
    let spoilers = shell.spoilers;
    let theme = shell.theme;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::Display/>
                {display_form(spoilers.enabled, theme, text)}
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

/// The spoiler protection's and theme media's form.
fn display_form(spoilers: bool, theme: ThemeChoice, text: Translations) -> impl IntoView + use<> {
    view! {
        <form class="settings-form" method="post" action="web/settings/display" data-in-place="">
            <label class="settings-toggle">
                <input type="checkbox" name="spoilers" value="true" checked=spoilers/>
                {text.get("FoxdenSpoilerProtection")}
            </label>
            <p class="settings-hint">{text.get("FoxdenSpoilerProtectionHelp")}</p>
            <label class="settings-toggle">
                <input type="checkbox" name="themesongs" value="true" checked=theme.songs/>
                {text.get("ThemeSongs")}
            </label>
            <p class="settings-hint">{text.get("EnableThemeSongsHelp")}</p>
            <label class="settings-toggle">
                <input type="checkbox" name="themevideos" value="true" checked=theme.videos/>
                {text.get("ThemeVideos")}
            </label>
            <p class="settings-hint">{text.get("EnableThemeVideosHelp")}</p>
            <button class="button" type="submit">{text.get("Save")}</button>
        </form>
    }
}

/// `POST /web/settings/display`: stores the spoiler protection and the
/// theme media choice.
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
    store.set_pref(theme_media::SONGS_KEY, form.has("themesongs").to_string());
    store.set_pref(theme_media::VIDEOS_KEY, form.has("themevideos").to_string());
    store.save_preferences(&state.api, &caller).await?;
    Ok(Redirect::to(&caller.base().web("settings/display")).into_response())
}
