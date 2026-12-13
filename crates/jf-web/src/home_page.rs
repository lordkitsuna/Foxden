//! The home page: the signed-in user's libraries.

use axum::extract::State;
use axum::response::Response;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::home_rows::HomeRows;
use crate::home_sections::HomeSections;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::shell_data::ShellData;
use crate::web_state::WebState;

/// jellyfin-web's hash routes (`#/details?id=`, `#!/list.html?parentId=`)
/// from old bookmarks, sent to our pages.
const LEGACY_LINKS: &str = include_str!("legacy_links.js");

/// `GET /web/`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller).await?;
    let sections = HomeSections::load(&state.api, &caller, &shell).await?;
    let views = shell.views.clone();
    let text = caller.translations();
    // The page refreshes itself when the server reports a change of the
    // user's data (`navigation.js`, over the WebSocket).
    let live = caller
        .token()
        .map(|token| format!("socket?api_key={token}&deviceId={}", caller.device_id()));
    let spoilers = shell.spoilers;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="visually-hidden">{text.get("Home")}</h1>
                <HomeRows sections=sections views=views/>
                <p class="home-tools">
                    <a class="button secondary" href="web/settings/home">{text.get("RsEditHome")}</a>
                </p>
                {live.map(|socket| view! { <div hidden=true data-live-socket=socket></div> })}
            </AppShell>
            <script nonce=use_nonce() inner_html=LEGACY_LINKS></script>
        }
    };
    let page = Page {
        title: text.get("Home"),
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
    };
    Ok(page_shell::render(page, body))
}
