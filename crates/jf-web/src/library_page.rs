//! A library or folder: its tabs, sort and filter choices, letters, the
//! items of one page in the poster grid island, and paging.

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::library_query::LibraryParams;
use crate::library_query::LibraryQuery;
use crate::library_toolbar::AlphabetPicker;
use crate::library_toolbar::LibraryToolbar;
use crate::library_view;
use crate::library_view::Tab;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::pager::Pager;
use crate::poster_card::PosterCard;
use crate::poster_grid::PosterGrid;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::web_state::WebState;

const CARD_WIDTH: u32 = 160;

/// `GET /web/library/{id}?tab=&sort=&order=&filter=&letter=&start=`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(params): Query<LibraryParams>,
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
    let tabs = library_view::tabs(folder.collection_type);
    let query = LibraryQuery::from_params(&id, &params, tabs);
    let items: BaseItemDtoQueryResult = state.api.get(&caller, &query.api_path(&id)).await?;
    let title = folder.name.unwrap_or_default();
    let listing = Listing {
        heading: title.clone(),
        tabs,
        query,
        items,
    };
    let body = move || view! { <AppShell shell=shell><LibraryListing listing=listing/></AppShell> };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
    };
    Ok(page_shell::render(page, body))
}

/// What a library page lists.
#[derive(Debug, Clone)]
struct Listing {
    heading: String,
    tabs: &'static [Tab],
    query: LibraryQuery,
    items: BaseItemDtoQueryResult,
}

/// The heading, toolbar, letters, grid and pager.
#[component]
fn LibraryListing(listing: Listing) -> impl IntoView {
    let text = expect_context::<Translations>();
    let total = u32::try_from(listing.items.total_record_count).unwrap_or(0);
    let shown = u32::try_from(listing.items.items.len()).unwrap_or(0);
    let item_count = text.format("ItemCount", &total.to_string());
    let query = listing.query;
    view! {
        <h1 class="page-title">{listing.heading}<small>{item_count}</small></h1>
        <LibraryToolbar tabs=listing.tabs query=query.clone()/>
        <AlphabetPicker query=query.clone()/>
        <PosterGrid initial_width=CARD_WIDTH label=text.get("LabelSize").to_owned()>
            {listing.items.items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
        </PosterGrid>
        <Pager query=query shown=shown total=total/>
    }
}
