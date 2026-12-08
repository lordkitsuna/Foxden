//! The search page (`/web/search?q=`): jellyfin-web 10.11.11's search
//! (`features/search`) on the server: artists, people, other videos and
//! the items of the searched types, asked at once, grouped by type into
//! sections in jellyfin-web's order. A plain GET form; `navigation.js`
//! sends it while the user types (`data-live-search`) and keeps the
//! field focused.

use axum::extract::Query;
use axum::extract::State;
use axum::response::Response;
use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::item_row::ItemRow;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::poster_card::PosterCard;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::web_state::WebState;
use crate::wide_card::CardArt;
use crate::wide_card::WideCard;

/// jellyfin-web's `QUERY_OPTIONS`.
const OPTIONS: &str = "Fields=PrimaryImageAspectRatio,CanDelete,MediaSourceCount\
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

/// The page's query.
#[derive(Debug, Default, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// One section of results.
#[derive(Debug, Clone)]
pub struct SearchSection {
    /// The jellyfin-web string naming it.
    pub title: &'static str,
    pub items: Vec<BaseItemDto>,
    /// Wide cards (episodes, videos), else posters.
    pub wide: bool,
}

/// `GET /web/search`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<SearchQuery>,
) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let term = query.q.trim().to_owned();
    let sections = if term.is_empty() {
        Vec::new()
    } else {
        search(&state.api, &caller, &term).await?
    };
    let text = caller.translations();
    let title = text.get("Search");
    let empty =
        (!term.is_empty() && sections.is_empty()).then(|| text.format("SearchResultsEmpty", &term));
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="visually-hidden">{title}</h1>
                <form class="search-form" method="get" action="web/search" role="search" data-live-search="">
                    <input class="search-field" type="search" name="q" value=term
                        placeholder=title aria-label=title autocomplete="off" autofocus=true/>
                </form>
                {empty.map(|message| view! { <p class="search-empty">{message}</p> })}
                {sections.into_iter().map(|section| view! { <ResultRow section=section/> }).collect_view()}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
    };
    Ok(page_shell::render(page, body))
}

/// One section as a row of cards.
#[component]
fn ResultRow(section: SearchSection) -> impl IntoView {
    let text = expect_context::<crate::translations::Translations>();
    let wide = section.wide;
    let cards = section
        .items
        .into_iter()
        .map(|item| {
            if wide {
                view! { <WideCard item=item art=CardArt::Own/> }.into_any()
            } else {
                view! { <PosterCard item=item/> }.into_any()
            }
        })
        .collect_view();
    view! { <ItemRow title=text.get(section.title).to_owned()>{cards}</ItemRow> }
}

/// Asks the four searches at once and groups their answers.
async fn search(
    api: &ApiClient,
    caller: &Caller,
    term: &str,
) -> Result<Vec<SearchSection>, ApiFailure> {
    let term: String = form_urlencoded::byte_serialize(term.as_bytes()).collect();
    let types: Vec<String> = ITEM_TYPES.iter().map(ToString::to_string).collect();
    let artists = format!("/Artists?SearchTerm={term}&Limit=100&{OPTIONS}");
    let people = format!("/Persons?SearchTerm={term}&Limit=100&{OPTIONS}");
    let videos = format!(
        "/Items?Recursive=true&MediaTypes=Video&ExcludeItemTypes=Movie,Episode,TvChannel\
         &SearchTerm={term}&Limit=100&{OPTIONS}"
    );
    let items = format!(
        "/Items?Recursive=true&IncludeItemTypes={}&IsMissing=false&SearchTerm={term}&Limit=800&{OPTIONS}",
        types.join(",")
    );
    let (artists, people, videos, items) = futures_util::join!(
        api.get::<BaseItemDtoQueryResult>(caller, &artists),
        api.get::<BaseItemDtoQueryResult>(caller, &people),
        api.get::<BaseItemDtoQueryResult>(caller, &videos),
        api.get::<BaseItemDtoQueryResult>(caller, &items),
    );
    Ok(sections(Found {
        artists: artists?.items,
        people: people?.items,
        videos: videos?.items,
        items: items?.items,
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
fn sections(found: Found) -> Vec<SearchSection> {
    let mut sections = vec![
        SearchSection {
            title: "Artists",
            items: found.artists,
            wide: false,
        },
        SearchSection {
            title: "People",
            items: found.people,
            wide: false,
        },
        SearchSection {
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
        sections.push(SearchSection {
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
