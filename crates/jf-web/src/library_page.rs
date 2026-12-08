//! A library or folder: its items in the poster grid island.

use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_header::PageHeader;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::poster_card::PosterCard;
use crate::poster_grid::PosterGrid;
use crate::web_state::WebState;

/// Items shown at once (paging and virtualized grids come in P15.7).
const PAGE_SIZE: u32 = 300;
const CARD_WIDTH: u32 = 160;

/// `GET /web/library/{id}`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let folder: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let query = format!(
        "/Items?ParentId={id}&SortBy=SortName&SortOrder=Ascending&Limit={PAGE_SIZE}\
         &Fields=PrimaryImageAspectRatio&EnableImageTypes=Primary&ImageTypeLimit=1"
    );
    let items: BaseItemDtoQueryResult = state.api.get(&caller, &query).await?;
    let title = folder.name.unwrap_or_default();
    let heading = title.clone();
    let body = move || {
        view! {
            <PageHeader/>
            <main>
                <h1>{heading}</h1>
                <PosterGrid initial_width=CARD_WIDTH>
                    {items.items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
                </PosterGrid>
            </main>
        }
    };
    let page = Page {
        title: &title,
        base: caller.base(),
        options: &state.options,
        hydration: Hydration::Islands,
    };
    Ok(page_shell::render(page, body))
}
