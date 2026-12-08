//! `MusicRows`: the music lists of an item's page: an album's tracks and
//! more from its artist, a track's more from its artist, an artist's
//! albums and the albums it appears on (jellyfin-web's `renderChildren`,
//! `renderMoreFromArtist` and `itemsByName`).

use jf_model::JfGuid;
use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::item_row::ItemRow;
use crate::poster_card::PosterCard;
use crate::track_list::TrackList;
use crate::translations::Translations;

/// What `MusicRows` shows for one page.
#[derive(Debug, Clone, Default)]
pub struct MusicLists {
    /// The page's item kind.
    pub kind: BaseItemKind,
    /// The album artists of an album or track.
    pub album_artists: Vec<JfGuid>,
    /// The name of the first of them ("More from ...").
    pub first_artist: Option<String>,
    /// An album's tracks.
    pub tracks: Vec<BaseItemDto>,
    /// An artist's own albums.
    pub albums: Vec<BaseItemDto>,
    /// Other albums of an album's or track's artists, or the albums an
    /// artist appears on.
    pub more_albums: Vec<BaseItemDto>,
}

/// The rows for `lists`; nothing for other kinds of items.
#[component]
pub fn MusicRows(lists: MusicLists) -> impl IntoView {
    let text = expect_context::<Translations>();
    let MusicLists {
        kind,
        album_artists,
        first_artist,
        tracks,
        albums,
        more_albums,
    } = lists;
    let tracks = (!tracks.is_empty()).then(|| {
        view! {
            <section class="row tracks">
                <h2 class="section-title">{text.get("HeaderTracks")}</h2>
                <TrackList tracks=tracks album_artists=album_artists/>
            </section>
        }
    });
    let albums = (!albums.is_empty()).then(|| album_grid(text.get("Albums").to_owned(), albums));
    let more_title = if kind == BaseItemKind::MusicArtist {
        text.get("HeaderAppearsOn").to_owned()
    } else {
        text.format("MoreFromValue", first_artist.as_deref().unwrap_or_default())
    };
    let more = (!more_albums.is_empty()).then(|| {
        view! {
            <ItemRow title=more_title>
                {more_albums.into_iter().map(|album| view! { <PosterCard item=album/> }).collect_view()}
            </ItemRow>
        }
    });
    view! { {tracks} {albums} {more} }
}

/// A titled grid of album covers.
fn album_grid(title: String, albums: Vec<BaseItemDto>) -> impl IntoView {
    view! {
        <section class="row">
            <h2 class="section-title">{title}</h2>
            <div class="poster-grid albums">
                {albums.into_iter().map(|album| view! { <PosterCard item=album/> }).collect_view()}
            </div>
        </section>
    }
}
