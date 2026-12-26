//! The search page (`/web/search?q=`): jellyfin-web 10.11.11's search
//! (`features/search`) on the server: artists, people, other videos and
//! the items of the searched types, asked at once, grouped by type into
//! sections in jellyfin-web's order. A plain GET form; `navigation.js`
//! sends it while the user types (`data-live-search`) and keeps the
//! field focused. Those searches (`X-Foxden-Live-Search`) ask for fewer
//! results than jellyfin-web's (800 items): a page each pause in typing.

use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::header;
use axum::response::Response;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::card_section::CardSection;
use crate::card_section::CardSectionRow;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::web_state::WebState;

/// jellyfin-web's `QUERY_OPTIONS`.
const OPTIONS: &str = "Fields=PrimaryImageAspectRatio,CanDelete,CanDownload,MediaSourceCount\
                       &EnableTotalRecordCount=false&ImageTypeLimit=1";

/// The item types searched outside a library (jellyfin-web's
/// `getItemTypesFromCollectionType` without one).
const ITEM_TYPES: [BaseItemKind; 12] = [
    BaseItemKind::Movie,
    BaseItemKind::Series,
    BaseItemKind::Episode,
    BaseItemKind::Playlist,
    BaseItemKind::MusicAlbum,
    BaseItemKind::Audio,
    BaseItemKind::TvChannel,
    BaseItemKind::PhotoAlbum,
    BaseItemKind::Photo,
    BaseItemKind::AudioBook,
    BaseItemKind::Book,
    BaseItemKind::BoxSet,
];

/// jellyfin-web's `SEARCH_SECTIONS_SORT_ORDER`.
const SECTION_ORDER: [&str; 16] = [
    "Movies",
    "Shows",
    "Episodes",
    "People",
    "Playlists",
    "Artists",
    "Albums",
    "Songs",
    "HeaderVideos",
    "Programs",
    "Channels",
    "HeaderPhotoAlbums",
    "Photos",
    "HeaderAudioBooks",
    "Books",
    "Collections",
];

/// The header `navigation.js` sends with a search made while typing.
const LIVE_SEARCH: &str = "x-foxden-live-search";

/// How many results each search asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Limits {
    /// Artists, people and other videos, each.
    names: u32,
    /// The items of the searched types, together.
    items: u32,
}

impl Limits {
    /// jellyfin-web's.
    const FULL: Self = Self {
        names: 100,
        items: 800,
    };
    /// While the user types.
    const LIVE: Self = Self {
        names: 24,
        items: 120,
    };

    fn for_request(headers: &HeaderMap) -> Self {
        if headers.contains_key(LIVE_SEARCH) {
            Self::LIVE
        } else {
            Self::FULL
        }
    }
}

/// The page's query.
#[derive(Debug, Default, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// `GET /web/search`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Result<Response, PageError> {
    let limits = Limits::for_request(&headers);
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let term = query.q.trim().to_owned();
    let sections = if term.is_empty() {
        Vec::new()
    } else {
        search(&state.api, &caller, &term, limits).await?
    };
    let text = caller.translations();
    let title = text.get("Search");
    let empty =
        (!term.is_empty() && sections.is_empty()).then(|| text.format("SearchResultsEmpty", &term));
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="visually-hidden">{title}</h1>
                <form class="search-form" method="get" action="web/search" role="search" data-live-search="">
                    <input class="search-field" type="search" name="q" value=term
                        placeholder=title aria-label=title autocomplete="off" autofocus=true/>
                </form>
                {empty.map(|message| view! { <p class="search-empty">{message}</p> })}
                {sections.into_iter().map(|section| view! { <CardSectionRow section=section/> }).collect_view()}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    let mut response = page_shell::render(page, body);
    // The same address answers a live search with fewer results.
    response
        .headers_mut()
        .append(header::VARY, HeaderValue::from_static(LIVE_SEARCH));
    Ok(response)
}

/// Asks the four searches at once and groups their answers.
async fn search(
    api: &ApiClient,
    caller: &Caller,
    term: &str,
    limits: Limits,
) -> Result<Vec<CardSection>, ApiFailure> {
    let Limits {
        names,
        items: item_limit,
    } = limits;
    let term: String = form_urlencoded::byte_serialize(term.as_bytes()).collect();
    let types: Vec<String> = ITEM_TYPES.iter().map(ToString::to_string).collect();
    let artists = format!("/Artists?SearchTerm={term}&Limit={names}&{OPTIONS}");
    let people = format!("/Persons?SearchTerm={term}&Limit={names}&{OPTIONS}");
    let videos = format!(
        "/Items?Recursive=true&MediaTypes=Video&ExcludeItemTypes=Movie,Episode,TvChannel\
         &SearchTerm={term}&Limit={names}&{OPTIONS}"
    );
    let items = format!(
        "/Items?Recursive=true&IncludeItemTypes={}&IsMissing=false&SearchTerm={term}&Limit={item_limit}&{OPTIONS}",
        types.join(",")
    );
    let (artists, people, videos, found) = futures_util::join!(
        api.get::<BaseItemDtoQueryResult>(caller, &artists),
        api.get::<BaseItemDtoQueryResult>(caller, &people),
        api.get::<BaseItemDtoQueryResult>(caller, &videos),
        api.get::<BaseItemDtoQueryResult>(caller, &items),
    );
    Ok(sections(Found {
        artists: artists?.items,
        people: people?.items,
        videos: videos?.items,
        items: found?.items,
    }))
}

/// The four answers.
#[derive(Debug, Default)]
struct Found {
    artists: Vec<BaseItemDto>,
    people: Vec<BaseItemDto>,
    videos: Vec<BaseItemDto>,
    items: Vec<BaseItemDto>,
}

/// The answers as sections: artists, people, videos, then each searched
/// type, empty ones left out, in jellyfin-web's order.
fn sections(found: Found) -> Vec<CardSection> {
    let mut sections = vec![
        CardSection {
            title: "Artists",
            items: found.artists,
            wide: false,
        },
        CardSection {
            title: "People",
            items: found.people,
            wide: false,
        },
        CardSection {
            title: "HeaderVideos",
            items: found.videos,
            wide: true,
        },
    ];
    for kind in ITEM_TYPES {
        let items: Vec<BaseItemDto> = found
            .items
            .iter()
            .filter(|item| item.r#type == kind)
            .cloned()
            .collect();
        sections.push(CardSection {
            title: title_of(kind),
            items,
            wide: kind == BaseItemKind::Episode,
        });
    }
    sections.retain(|section| !section.items.is_empty());
    sections.sort_by_key(|section| {
        SECTION_ORDER
            .iter()
            .position(|title| *title == section.title)
            .unwrap_or(SECTION_ORDER.len())
    });
    sections
}

/// jellyfin-web's `getTitleFromType`.
fn title_of(kind: BaseItemKind) -> &'static str {
    match kind {
        BaseItemKind::Movie => "Movies",
        BaseItemKind::Series => "Shows",
        BaseItemKind::Episode => "Episodes",
        BaseItemKind::Playlist => "Playlists",
        BaseItemKind::MusicAlbum => "Albums",
        BaseItemKind::Audio => "Songs",
        BaseItemKind::TvChannel => "Channels",
        BaseItemKind::PhotoAlbum => "HeaderPhotoAlbums",
        BaseItemKind::Photo => "Photos",
        BaseItemKind::AudioBook => "HeaderAudioBooks",
        BaseItemKind::Book => "Books",
        _ => "Collections",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: BaseItemKind, name: &str) -> BaseItemDto {
        BaseItemDto {
            r#type: kind,
            name: Some(name.to_owned()),
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn searches_while_typing_ask_for_fewer() {
        let mut headers = HeaderMap::new();
        assert_eq!(
            Limits::for_request(&headers),
            Limits::FULL,
            "jellyfin-web's"
        );
        headers.insert(LIVE_SEARCH, HeaderValue::from_static("1"));
        let live = Limits::for_request(&headers);
        assert_eq!(live, Limits::LIVE, "navigation.js's live search");
        assert!(
            live.items < Limits::FULL.items && live.names < Limits::FULL.names,
            "fewer: {live:?}"
        );
    }

    #[test]
    fn answers_group_in_jellyfin_web_order() {
        let found = Found {
            artists: vec![item(BaseItemKind::MusicArtist, "Kito Mare")],
            people: vec![item(BaseItemKind::Person, "Ada Lind")],
            videos: Vec::new(),
            items: vec![
                item(BaseItemKind::Audio, "Blue Hour"),
                item(BaseItemKind::Episode, "Neon Rain"),
                item(BaseItemKind::Movie, "Heat"),
                item(BaseItemKind::BoxSet, "Heists"),
            ],
        };
        let sections = sections(found);
        let titles: Vec<&str> = sections.iter().map(|section| section.title).collect();
        assert_eq!(
            titles,
            [
                "Movies",
                "Episodes",
                "People",
                "Artists",
                "Songs",
                "Collections"
            ],
            "empty sections are left out"
        );
        assert!(sections[1].wide, "episodes as wide cards");
        assert_eq!(BaseItemKind::BoxSet.to_string(), "BoxSet", "the wire names");
    }
}
