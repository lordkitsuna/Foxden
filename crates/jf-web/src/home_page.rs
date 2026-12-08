//! The home page: the signed-in user's libraries.

use axum::extract::State;
use axum::response::Response;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;

use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_header::PageHeader;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::poster_card::PosterCard;
use crate::web_state::WebState;

/// jellyfin-web's hash routes (`#/details?id=`, `#!/list.html?parentId=`)
/// from old bookmarks, sent to our pages.
const LEGACY_LINKS: &str = include_str!("legacy_links.js");

/// `GET /web/`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let views: BaseItemDtoQueryResult = state.api.get(&caller, "/UserViews").await?;
    let body = move || {
        view! {
            <PageHeader/>
            <main>
                <h1>"Libraries"</h1>
                <div class="poster-grid" style="--card:260px">
                    {views.items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
                </div>
            </main>
            <script inner_html=LEGACY_LINKS></script>
        }
    };
    let page = Page {
        title: "Home",
        base: caller.base(),
        options: &state.options,
        hydration: Hydration::None,
    };
    Ok(page_shell::render(page, body))
}
