//! The favourites page (`/web/favorites`): jellyfin-web 10.11.11's
//! Favorites tab (`controllers/favorites.js`) on the server: one query per
//! section (the user's favourite items of a type, artists and people from
//! their own routes), asked at once, shown in its order with its titles;
//! empty sections left out.

use axum::extract::State;
use axum::response::Response;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;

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

/// jellyfin-web's query options for every section.
const OPTIONS: &str = "SortBy=SeriesSortName,SortName&SortOrder=Ascending&Filters=IsFavorite\
                       &Recursive=true&Fields=PrimaryImageAspectRatio,CanDelete,CanDownload&CollapseBoxSetItems=false\
                       &ExcludeLocationTypes=Virtual&EnableTotalRecordCount=false&Limit=20";

/// One section: its title, the item type asked for, wide cards or not.
#[derive(Debug, Clone, Copy)]
struct Kind {
    title: &'static str,
    item_type: &'static str,
    wide: bool,
}

/// jellyfin-web's sections, in its order.
const KINDS: [Kind; 16] = [
    Kind {
        title: "Movies",
        item_type: "Movie",
        wide: false,
    },
    Kind {
        title: "Shows",
        item_type: "Series",
        wide: false,
    },
    Kind {
        title: "HeaderSeasons",
        item_type: "Season",
        wide: false,
    },
    Kind {
        title: "Episodes",
        item_type: "Episode",
        wide: true,
    },
    Kind {
        title: "HeaderVideos",
        item_type: "Video",
        wide: true,
    },
    Kind {
        title: "MusicVideos",
        item_type: "MusicVideo",
        wide: true,
    },
    Kind {
        title: "Collections",
        item_type: "BoxSet",
        wide: false,
    },
    Kind {
        title: "Playlists",
        item_type: "Playlist",
        wide: false,
    },
    Kind {
        title: "People",
        item_type: "Person",
        wide: false,
    },
    Kind {
        title: "Artists",
        item_type: "MusicArtist",
        wide: false,
    },
    Kind {
        title: "Albums",
        item_type: "MusicAlbum",
        wide: false,
    },
    Kind {
        title: "Songs",
        item_type: "Audio",
        wide: false,
    },
    Kind {
        title: "Books",
        item_type: "Book",
        wide: false,
    },
    Kind {
        title: "Channels",
        item_type: "TvChannel",
        wide: true,
    },
    Kind {
        title: "HeaderPhotoAlbums",
        item_type: "PhotoAlbum",
        wide: true,
    },
    Kind {
        title: "Photos",
        item_type: "Photo",
        wide: true,
    },
];

/// `GET /web/favorites`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Favorites);
    let sections = load(&state.api, &caller).await?;
    let text = caller.translations();
    let title = text.get("Favorites");
    let empty = sections
        .is_empty()
        .then(|| text.get("MessageNoFavoritesAvailable"));
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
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
    Ok(page_shell::render(page, body))
}

/// Every section's favourites, asked at once.
async fn load(api: &ApiClient, caller: &Caller) -> Result<Vec<CardSection>, ApiFailure> {
    let calls = KINDS.iter().map(|kind| {
        let path = query_path(kind.item_type);
        async move { api.get::<BaseItemDtoQueryResult>(caller, &path).await }
    });
    let answers = futures_util::future::join_all(calls).await;
    let mut sections = Vec::new();
    for (kind, answer) in KINDS.iter().zip(answers) {
        let items = answer?.items;
        if !items.is_empty() {
            sections.push(CardSection {
                title: kind.title,
                items,
                wide: kind.wide,
            });
        }
    }
    Ok(sections)
}

/// Where a section's favourites are asked (artists and people have
/// routes of their own).
fn query_path(item_type: &str) -> String {
    match item_type {
        "MusicArtist" => format!("/Artists?{OPTIONS}"),
        "Person" => format!("/Persons?{OPTIONS}"),
        _ => format!("/Items?IncludeItemTypes={item_type}&{OPTIONS}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_ask_as_jellyfin_web_does() {
        assert!(query_path("MusicArtist").starts_with("/Artists?SortBy="));
        assert!(query_path("Person").starts_with("/Persons?"));
        let movies = query_path("Movie");
        assert!(
            movies.starts_with("/Items?IncludeItemTypes=Movie&")
                && movies.contains("Filters=IsFavorite")
                && movies.contains("Limit=20"),
            "{movies}"
        );
    }
}
