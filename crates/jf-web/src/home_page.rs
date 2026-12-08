//! The home page: the signed-in user's libraries.

use axum::extract::State;
use axum::response::Html;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;

use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_header::PageHeader;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::poster_card::PosterCard;
use crate::web_state::WebState;

/// `GET /rs/web/`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Html<String>, PageError> {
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
        }
    };
    Ok(page_shell::render(
        "Home",
        &state.options,
        Hydration::None,
        body,
    ))
}
