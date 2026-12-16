//! `SongTable`: songs as a dense table (P15.10c): a play button, title,
//! artists, album, length, plays and date added, the "⋯" queue menu of
//! track rows; on a library page the column headers sort the table
//! through the page's query. The table carries the music player's
//! entries (`data-music-queue`, ADR 0035).

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::icon::Icon;
use crate::icon::IconName;
use crate::library_query::LibraryQuery;
use crate::library_query::SortOrder;
use crate::library_view::SONG_SORTS;
use crate::music_entries;
use crate::track_list;
use crate::track_list::QueueMenu;
use crate::translations::Translations;

/// `songs` in a table; `query` makes its headers sort links.
#[component]
pub fn SongTable(songs: Vec<BaseItemDto>, query: Option<LibraryQuery>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let queue = music_entries::json(&songs);
    let mut headers = Vec::new();
    for sort in SONG_SORTS {
        let label = text.get(sort.label_key);
        let header = match &query {
            Some(query) => {
                let current = query.sort == *sort;
                let aria_sort = current.then_some(match query.order {
                    SortOrder::Ascending => "ascending",
                    SortOrder::Descending => "descending",
                });
                view! { <th scope="col" aria-sort=aria_sort><a href=query.sorted_by(*sort)>{label}</a></th> }.into_any()
            }
            None => view! { <th scope="col">{label}</th> }.into_any(),
        };
        headers.push(header);
    }
    let mut rows = Vec::new();
    for (index, song) in songs.into_iter().enumerate() {
        rows.push(view! { <SongRow song=song index=index/> });
    }
    view! {
        <table class="song-table" data-music-queue=queue>
            <thead><tr><th class="song-play" scope="col"></th>{headers}<th scope="col"></th></tr></thead>
            <tbody>{rows}</tbody>
        </table>
    }
}

/// One song: play, title, artists, album, length, plays, date added,
/// the queue menu.
#[component]
fn SongRow(song: BaseItemDto, index: usize) -> impl IntoView {
    let text = expect_context::<Translations>();
    let artists = match song.artists.as_deref() {
        Some(artists) if !artists.is_empty() => artists.join(", "),
        _ => song.album_artist.clone().unwrap_or_default(),
    };
    let album = song.album.clone().map(|name| match song.album_id {
        Some(album) => view! { <a href=format!("web/item/{album}")>{name}</a> }.into_any(),
        None => name.into_any(),
    });
    let length = song.run_time_ticks.map(track_list::running_time);
    let plays = song.user_data.as_ref().map_or(0, |data| data.play_count);
    let added = song
        .date_created
        .map(|date| date.into_datetime().format("%Y-%m-%d").to_string());
    view! {
        <tr class="song">
            <td class="song-play">
                <button class="track-play" type="button" data-music-play="" data-music-index=index aria-label=text.get("Play")>
                    <Icon name=IconName::Play/>
                </button>
            </td>
            <td class="song-title"><a href=format!("web/item/{}", song.id)>{song.name.clone().unwrap_or_default()}</a></td>
            <td>{artists}</td>
            <td>{album}</td>
            <td class="num">{length}</td>
            <td class="num">{plays}</td>
            <td class="num">{added}</td>
            <td class="song-menu"><QueueMenu id=format!("song-menu-{index}") index=Some(index) queue=None/></td>
        </tr>
    }
}
