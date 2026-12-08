//! The display settings (`/web/settings/display`): the display language,
//! kept in the browser as jellyfin-web keeps it and in the cookie our
//! pages are rendered by (`local_fields::language_field`).

use axum::extract::State;
use axum::response::Response;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::local_fields;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::web_state::WebState;

/// `GET /web/settings/display`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let text = caller.translations();
    let title = text.get("Settings");
    let language = local_fields::language_field(&caller, &shell.user_id, text);
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::Display/>
                {language}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
    };
    Ok(page_shell::render(page, body))
}
