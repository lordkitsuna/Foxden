//! A library or folder: its tabs, sort and filter choices, letters, the
//! items of one page in the poster grid, and paging.

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::QueryFiltersLegacy;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::display_choices::DisplayChoices;
use crate::filter_panel::FilterPanel;
use crate::filter_panel::FilterValues;
use crate::icon::Icon;
use crate::icon::IconName;
use crate::library_filters;
use crate::library_query::LibraryParams;
use crate::library_query::LibraryQuery;
use crate::library_suggestions::LibrarySuggestions;
use crate::library_suggestions::Suggestions;
use crate::library_toolbar::AlphabetPicker;
use crate::library_toolbar::LibraryToolbar;
use crate::library_view;
use crate::library_view::Tab;
use crate::library_view::TabKind;
use crate::music_entries;
use crate::name_tile::NameTile;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::pager::Pager;
use crate::poster_card::PosterCard;
use crate::poster_grid::PosterGrid;
use crate::saved_sort::SavedSort;
use crate::selection_bar::SelectionBar;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::song_table::SongTable;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;
use crate::web_state::WebState;
use crate::wide_card::CardArt;
use crate::wide_card::WideCard;

const CARD_WIDTH: u32 = 160;
const WIDE_CARD_WIDTH: u32 = 240;

/// `GET /web/library/{id}?tab=&sort=&order=&letter=&start=`, the filters
/// (`LibraryFilters`) and a genre, artist or studio to narrow to.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(params): Query<LibraryParams>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    caller: Caller,
) -> Result<Response, PageError> {
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    // The calls that need nothing from each other run together: the
    // shell with the folder, then the listing with what it narrows to.
    let folder_path = format!("/Items/{id}");
    let (shell, folder) = futures_util::join!(
        ShellData::load(&state.api, &caller),
        state.api.get::<BaseItemDto>(&caller, &folder_path),
    );
    let shell = shell?.in_section(Section::Library(id.clone()));
    let folder = folder?;
    let tabs = library_view::tabs(folder.collection_type);
    // A sort chosen here is kept for the tab; an address without one
    // takes the kept one.
    let chose_sort = params.sort.is_some();
    let tab_id = tabs
        .iter()
        .find(|tab| params.tab.as_deref() == Some(tab.id))
        .or_else(|| tabs.first())
        .map_or("", |tab| tab.id);
    let params = SavedSort::fill(params, &headers, tab_id);
    let query = LibraryQuery::from_params(&id, &params, raw.as_deref().unwrap_or(""), tabs)
        .with_page_size(shell.display.page_size);
    let saved_sort = (chose_sort && query.tab.kind != TabKind::Suggestions)
        .then(|| SavedSort::header(&caller, &id, &query));
    let listed = async {
        if query.tab.kind == TabKind::Suggestions {
            let suggestions =
                Suggestions::load(&state.api, &caller, &id, folder.collection_type).await?;
            Ok::<_, ApiFailure>((BaseItemDtoQueryResult::default(), suggestions))
        } else {
            let items = state.api.get(&caller, &query.api_path(&id)).await?;
            Ok((items, Suggestions::default()))
        }
    };
    let narrowed = async {
        let narrowed_to = query
            .genre
            .as_ref()
            .or(query.artist.as_ref())
            .or(query.studio.as_ref())?;
        state
            .api
            .get::<BaseItemDto>(&caller, &format!("/Items/{narrowed_to}"))
            .await
            .ok()
            .and_then(|item| item.name)
    };
    // A playlist plays in the music player (ADR 0035).
    let queue = async {
        if folder.r#type != BaseItemKind::Playlist {
            return Ok(None);
        }
        let path = format!("/Playlists/{id}/Items?Limit={PLAYLIST_TRACKS}");
        let tracks: BaseItemDtoQueryResult = state.api.get(&caller, &path).await?;
        Ok::<_, ApiFailure>(music_entries::json(&tracks.items))
    };
    let (listed, narrowed_by, music_queue) = futures_util::join!(listed, narrowed, queue);
    let (items, suggestions) = listed?;
    let music_queue = music_queue?;
    let shell = if music_queue.is_some() || query.tab.kind == TabKind::Songs {
        shell.with_music_player(&caller)
    } else {
        shell
    };
    let title = folder.name.unwrap_or_default();
    // The filter dialog's values come when it opens.
    let filter_values = format!("{}/filters?{}", query.page, raw.as_deref().unwrap_or(""));
    let listing = Listing {
        music_queue,
        heading: title.clone(),
        tabs,
        query,
        items,
        narrowed_by,
        filter_values,
        suggestions,
    };
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || view! { <AppShell shell=shell><LibraryListing listing=listing/></AppShell> };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
        spoilers,
        display,
    };
    let mut response = page_shell::render(page, body);
    if let Some(cookie) = saved_sort {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// `GET /web/library/{id}/filters` with the library page's query: the
/// values its filter dialog lists (`/Items/Filters`), which
/// `navigation.js` fetches when the dialog opens.
pub async fn show_filter_values(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(params): Query<LibraryParams>,
    RawQuery(raw): RawQuery,
    caller: Caller,
) -> Result<Response, PageError> {
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let folder: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let tabs = library_view::tabs(folder.collection_type);
    let query = LibraryQuery::from_params(&id, &params, raw.as_deref().unwrap_or(""), tabs);
    let options = if library_filters::has_dialog(&query.tab) {
        let path = format!(
            "/Items/Filters?ParentId={id}&IncludeItemTypes={}",
            query.tab.item_types
        );
        state.api.get(&caller, &path).await.unwrap_or_default()
    } else {
        QueryFiltersLegacy::default()
    };
    let title = folder.name.unwrap_or_default();
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    Ok(page_shell::render(page, move || {
        view! { <FilterValues query=query options=options/> }
    }))
}

/// The most tracks a playlist's "Play" queues.
const PLAYLIST_TRACKS: u32 = 500;

/// What a library page lists.
#[derive(Debug, Clone)]
struct Listing {
    /// A playlist's tracks for the music player, as JSON entries.
    music_queue: Option<String>,
    heading: String,
    tabs: &'static [Tab],
    query: LibraryQuery,
    items: BaseItemDtoQueryResult,
    /// The genre, artist or studio the items are narrowed to, by name.
    narrowed_by: Option<String>,
    /// Where the filter panel's listed values are (`FilterValues`).
    filter_values: String,
    /// The Suggestions tab's rows.
    suggestions: Suggestions,
}

/// The heading, toolbar, letters, the tab's cards and the pager.
#[component]
fn LibraryListing(listing: Listing) -> impl IntoView {
    let text = expect_context::<Translations>();
    let total = u32::try_from(listing.items.total_record_count).unwrap_or(0);
    let shown = u32::try_from(listing.items.items.len()).unwrap_or(0);
    // jellyfin-web's string has no singular.
    let item_count = if total == 1 {
        text.get("FoxdenOneItem").to_owned()
    } else {
        text.format("ItemCount", &total.to_string())
    };
    let query = listing.query;
    // The Suggestions tab is rows, not a list.
    let listed = query.tab.kind != TabKind::Suggestions;
    let play = listing.music_queue.map(|queue| {
        view! {
            <div class="actions">
                <button class="button play" type="button" data-music-play=queue>
                    <Icon name=IconName::Play/>
                    {text.get("Play")}
                </button>
            </div>
        }
    });
    let narrowed = listing.narrowed_by.map(|name| {
        let cleared = LibraryQuery {
            genre: None,
            artist: None,
            studio: None,
            start: 0,
            ..query.clone()
        };
        view! { <a class="pill narrowed" href=cleared.with_start(0)>{name}" ✕"</a> }
    });
    let cards = match query.tab.kind {
        TabKind::Genres | TabKind::Studios => {
            let first = listing.tabs[0];
            let name = if query.tab.kind == TabKind::Studios {
                "studio"
            } else {
                "genre"
            };
            let tiles = listing
                .items
                .items
                .into_iter()
                .map(|item| {
                    let href = format!("{}?tab={}&{name}={}", query.page, first.id, item.id);
                    view! { <NameTile item=item href=href/> }
                })
                .collect_view();
            view! { <div class="tile-grid">{tiles}</div> }.into_any()
        }
        TabKind::Songs => {
            view! { <SongTable songs=listing.items.items query=Some(query.clone())/> }.into_any()
        }
        TabKind::Suggestions => {
            view! { <LibrarySuggestions suggestions=listing.suggestions/> }.into_any()
        }
        TabKind::Items | TabKind::AlbumArtists | TabKind::Artists | TabKind::Playlists => {
            let artists = query.tab.kind == TabKind::AlbumArtists;
            // Episodes are stills with their series' name (jellyfin-web's
            // episodes tab), on wider cards.
            let episodes = query.tab.item_types == "Episode";
            let page = query.page.clone();
            let cards = listing
                .items
                .items
                .into_iter()
                .map(|item| {
                    if episodes {
                        return view! { <WideCard item=item art=CardArt::Own/> }.into_any();
                    }
                    let href = artists.then(|| format!("{page}?tab=albums&artist={}", item.id));
                    view! { <PosterCard item=item href=href/> }.into_any()
                })
                .collect_view();
            let width = if episodes {
                WIDE_CARD_WIDTH
            } else {
                CARD_WIDTH
            };
            let next = format!("/{}", query.with_start(query.start));
            view! {
                <div class="selectable" data-multi-select="">
                    <SelectionBar next=next/>
                    <PosterGrid initial_width=width label=text.get("LabelSize").to_owned()>{cards}</PosterGrid>
                </div>
            }
            .into_any()
        }
    };
    view! {
        <h1 class="page-title">{listing.heading}{listed.then(|| view! { <small>{item_count}</small> })}</h1>
        {play}
        <LibraryToolbar tabs=listing.tabs query=query.clone()/>
        <FilterPanel query=query.clone() options=QueryFiltersLegacy::default() values_href=listing.filter_values/>
        {narrowed}
        {listed.then(|| view! { <AlphabetPicker query=query.clone()/> })}
        {cards}
        {listed.then(|| view! { <Pager query=query shown=shown total=total/> })}
    }
}
