//! `TrackList`: an album's tracks as jellyfin-web's album page lists them
//! (`listView` with `showIndex: disc`): grouped by disc when there is more
//! than one (or the first is not disc 1), the track number, the name, the
//! artists when any track's differ from the album's, and the length.

use foxden_model::JfGuid;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::icon::Icon;
use crate::icon::IconName;
use crate::music_entries;
use crate::translations::Translations;

const TICKS_PER_SECOND: i64 = 10_000_000;

/// One disc's tracks.
#[derive(Debug, Clone, PartialEq)]
struct Disc {
    number: Option<i32>,
    tracks: Vec<BaseItemDto>,
}

/// The tracks of an album whose album artists are `album_artists`.
#[component]
pub fn TrackList(tracks: Vec<BaseItemDto>, album_artists: Vec<JfGuid>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let show_artists = tracks
        .iter()
        .any(|track| differs_from_album(track, &album_artists));
    // The music player's entries, once for every row (ADR 0035).
    let queue = music_entries::json(&tracks);
    let discs = discs(tracks);
    let headed = discs.len() > 1 || discs.first().and_then(|disc| disc.number).unwrap_or(1) > 1;
    let mut index = 0;
    let mut lists = Vec::new();
    for disc in discs {
        let heading = headed.then(|| {
            let number = disc.number.unwrap_or(1).to_string();
            view! { <h3 class="disc">{text.format("ValueDiscNumber", &number)}</h3> }
        });
        let mut rows = Vec::new();
        for track in disc.tracks {
            rows.push(view! { <TrackRow track=track index=index show_artists=show_artists/> });
            index += 1;
        }
        lists.push(view! {
            {heading}
            <ol class="track-list">{rows}</ol>
        });
    }
    view! { <div class="tracks" data-music-queue=queue>{lists}</div> }
}

#[component]
fn TrackRow(track: BaseItemDto, index: usize, show_artists: bool) -> impl IntoView {
    let text = expect_context::<Translations>();
    let href = format!("web/item/{}", track.id);
    let number = track
        .index_number
        .map(|number| number.to_string())
        .unwrap_or_default();
    let artists = show_artists.then(|| {
        let names: Vec<String> = track
            .artist_items
            .iter()
            .flatten()
            .filter_map(|artist| artist.name.clone())
            .collect();
        view! { <span class="track-artists">{names.join(", ")}</span> }
    });
    let length = track.run_time_ticks.map(running_time);
    let class = if track.user_data.as_ref().is_some_and(|data| data.played) {
        "track played"
    } else {
        "track"
    };
    view! {
        <li class=class>
            <span class="track-number">
                <span class="track-index">{number}</span>
                <button class="track-play" type="button" data-music-play="" data-music-index=index aria-label=text.get("Play")>
                    <Icon name=IconName::Play/>
                </button>
            </span>
            <span class="track-title"><a href=href>{track.name.clone().unwrap_or_default()}</a>{artists}</span>
            <span class="track-length">{length}</span>
            <QueueMenu id=format!("track-menu-{index}") index=Some(index) queue=None/>
        </li>
    }
}

/// The "⋯" menu queueing a row's track (`index` in its list's entries)
/// or a button's own entries (`queue`): "Play next", "Add to play
/// queue" (a popover, ADR 0035).
#[component]
pub fn QueueMenu(id: String, index: Option<usize>, queue: Option<String>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let own = queue.unwrap_or_default();
    view! {
        <button class="icon-button queue-more" type="button" popovertarget=id.clone() aria-label=text.get("ButtonMore")>
            <Icon name=IconName::More/>
        </button>
        <div class="menu queue-menu" id=id popover="auto">
            <button class="menu-item" type="button" data-music-play=own.clone() data-music-index=index data-music-mode="next">
                {text.get("PlayNext")}
            </button>
            <button class="menu-item" type="button" data-music-play=own data-music-index=index data-music-mode="add">
                {text.get("AddToPlayQueue")}
            </button>
        </div>
    }
}

/// Whether `track`'s artists are not exactly the album's.
fn differs_from_album(track: &BaseItemDto, album_artists: &[JfGuid]) -> bool {
    let mut artists: Vec<JfGuid> = track
        .artist_items
        .iter()
        .flatten()
        .map(|artist| artist.id)
        .collect();
    let mut album: Vec<JfGuid> = album_artists.to_vec();
    artists.sort_unstable_by_key(ToString::to_string);
    album.sort_unstable_by_key(ToString::to_string);
    artists != album
}

/// `tracks` (sorted by disc and number) cut into discs.
fn discs(tracks: Vec<BaseItemDto>) -> Vec<Disc> {
    let mut discs: Vec<Disc> = Vec::new();
    for track in tracks {
        match discs.last_mut() {
            Some(disc) if disc.number == track.parent_index_number => disc.tracks.push(track),
            _ => discs.push(Disc {
                number: track.parent_index_number,
                tracks: vec![track],
            }),
        }
    }
    discs
}

/// jellyfin-web's `getDisplayRunningTime`: "4:05", "1:02:03".
pub fn running_time(ticks: i64) -> String {
    let seconds = ticks / TICKS_PER_SECOND;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::objects::NameGuidPair;

    use super::*;

    fn guid(digit: char) -> JfGuid {
        digit.to_string().repeat(32).parse().expect("a GUID")
    }

    fn track(disc: i32, artist: char) -> BaseItemDto {
        BaseItemDto {
            parent_index_number: Some(disc),
            artist_items: Some(vec![NameGuidPair {
                id: guid(artist),
                name: None,
            }]),
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn tracks_split_into_discs() {
        let grouped = discs(vec![track(1, 'a'), track(1, 'a'), track(2, 'a')]);
        let sizes: Vec<(Option<i32>, usize)> = grouped
            .iter()
            .map(|disc| (disc.number, disc.tracks.len()))
            .collect();
        assert_eq!(sizes, [(Some(1), 2), (Some(2), 1)]);
    }

    #[test]
    fn guest_artists_differ_from_the_album() {
        assert!(!differs_from_album(&track(1, 'a'), &[guid('a')]), "same");
        assert!(differs_from_album(&track(1, 'b'), &[guid('a')]), "a guest");
    }

    #[test]
    fn lengths_read_like_jellyfin_web() {
        assert_eq!(running_time(245 * TICKS_PER_SECOND), "4:05");
        assert_eq!(running_time(3723 * TICKS_PER_SECOND), "1:02:03");
    }
}
