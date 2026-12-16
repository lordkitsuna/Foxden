//! `MusicRows`: the music lists of an item's page: an album's tracks and
//! more from its artist, a track's more from its artist, an artist's
//! albums and the albums it appears on (jellyfin-web's `renderChildren`,
//! `renderMoreFromArtist` and `itemsByName`).

use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::item_row::ItemRow;
use crate::poster_card::PosterCard;
use crate::song_table::SongTable;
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
    /// An artist's top tracks.
    pub top_tracks: Vec<BaseItemDto>,
}

/// Which list of an artist's page an album goes in (P15.10c, ADR 0035):
/// Jellyfin keeps no release type, so it is read from what it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumGroup {
    Album,
    SingleOrEp,
    Compilation,
}

/// The most tracks of a single or EP.
const SINGLE_OR_EP_TRACKS: i32 = 6;

/// The longest single or EP (30 minutes), in ticks.
const SINGLE_OR_EP_TICKS: i64 = 30 * 60 * 10_000_000;

impl AlbumGroup {
    /// A compilation's album artist is "Various Artists"; a single or EP
    /// has at most six tracks and lasts under 30 minutes; the rest are
    /// albums.
    pub fn of(album: &BaseItemDto) -> Self {
        let various = album
            .album_artist
            .as_deref()
            .is_some_and(|artist| artist.eq_ignore_ascii_case("Various Artists"));
        if various {
            return Self::Compilation;
        }
        let short = album
            .child_count
            .is_some_and(|tracks| (1..=SINGLE_OR_EP_TRACKS).contains(&tracks))
            && album
                .run_time_ticks
                .is_some_and(|ticks| ticks < SINGLE_OR_EP_TICKS);
        if short { Self::SingleOrEp } else { Self::Album }
    }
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
        top_tracks,
    } = lists;
    let top = (!top_tracks.is_empty()).then(|| {
        view! {
            <section class="row">
                <h2 class="section-title">{text.get("FoxdenTopTracks")}</h2>
                <SongTable songs=top_tracks query=None/>
            </section>
        }
    });
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    for album in albums {
        let slot = match AlbumGroup::of(&album) {
            AlbumGroup::Album => 0,
            AlbumGroup::SingleOrEp => 1,
            AlbumGroup::Compilation => 2,
        };
        groups[slot].push(album);
    }
    let [albums, singles, compilations] = groups;
    let tracks = (!tracks.is_empty()).then(|| {
        view! {
            <section class="row tracks">
                <h2 class="section-title">{text.get("HeaderTracks")}</h2>
                <TrackList tracks=tracks album_artists=album_artists/>
            </section>
        }
    });
    let albums = (!albums.is_empty()).then(|| album_grid(text.get("Albums").to_owned(), albums));
    let singles = (!singles.is_empty())
        .then(|| album_grid(text.get("FoxdenSinglesAndEps").to_owned(), singles));
    let compilations = (!compilations.is_empty())
        .then(|| album_grid(text.get("FoxdenCompilations").to_owned(), compilations));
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
    view! { {tracks} {top} {albums} {singles} {compilations} {more} }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn album(artist: &str, tracks: i32, minutes: i64) -> BaseItemDto {
        BaseItemDto {
            album_artist: Some(artist.to_owned()),
            child_count: Some(tracks),
            run_time_ticks: Some(minutes * 60 * 10_000_000),
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn albums_group_by_artist_track_count_and_length() {
        assert_eq!(
            AlbumGroup::of(&album("Various Artists", 14, 60)),
            AlbumGroup::Compilation
        );
        assert_eq!(
            AlbumGroup::of(&album("Lumen Drift", 1, 4)),
            AlbumGroup::SingleOrEp
        );
        assert_eq!(
            AlbumGroup::of(&album("Lumen Drift", 5, 22)),
            AlbumGroup::SingleOrEp
        );
        assert_eq!(
            AlbumGroup::of(&album("Lumen Drift", 6, 31)),
            AlbumGroup::Album,
            "too long"
        );
        assert_eq!(
            AlbumGroup::of(&album("Lumen Drift", 7, 25)),
            AlbumGroup::Album,
            "too many"
        );
        let unknown = BaseItemDto {
            child_count: None,
            ..album("Lumen Drift", 0, 10)
        };
        assert_eq!(
            AlbumGroup::of(&unknown),
            AlbumGroup::Album,
            "no count: an album"
        );
    }
}
