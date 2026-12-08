//! A library or folder: its items in the poster grid island.

use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::poster_card::PosterCard;
use crate::poster_grid::PosterGrid;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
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
    let shell = ShellData::load(&state.api, &caller).await?;
    let shell = shell.in_section(Section::Library(id.clone()));
    let folder: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let query = format!(
        "/Items?ParentId={id}&SortBy=SortName&SortOrder=Ascending&Limit={PAGE_SIZE}\
         &Fields=PrimaryImageAspectRatio&EnableImageTypes=Primary&ImageTypeLimit=1"
    );
    let items: BaseItemDtoQueryResult = state.api.get(&caller, &query).await?;
    let title = folder.name.unwrap_or_default();
    let heading = title.clone();
    let text = caller.translations();
    let item_count = text.format("ItemCount", &items.total_record_count.to_string());
    let size_label = text.get("LabelSize");
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{heading}<small>{item_count}</small></h1>
                <PosterGrid initial_width=CARD_WIDTH label=size_label.to_owned()>
                    {items.items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
                </PosterGrid>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
    };
    Ok(page_shell::render(page, body))
}
