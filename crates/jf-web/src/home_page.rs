//! The home page: the signed-in user's libraries.

use axum::extract::State;
use axum::response::Response;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::library_tile::LibraryTile;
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
    let views = shell.views.clone();
    let text = caller.translations();
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("HeaderLibraries")}</h1>
                <div class="tile-grid">
                    {views.into_iter().map(|view| view! { <LibraryTile view=view/> }).collect_view()}
                </div>
            </AppShell>
            <script inner_html=LEGACY_LINKS></script>
        }
    };
    let page = Page {
        title: text.get("Home"),
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
    };
    Ok(page_shell::render(page, body))
}
